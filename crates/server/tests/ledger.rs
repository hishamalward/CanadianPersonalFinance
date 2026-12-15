mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use common::{app_with, call, config, test_app, user};
use serde_json::{json, Value};
use sqlx::PgPool;
use stash_server::Config;

#[sqlx::test(migrations = "../../migrations")]
async fn manual_ledger_values_holdings_and_keeps_users_apart(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;

    let (status, acct) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "My TFSA", "kind": "TFSA"}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = acct["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "My TFSA", "kind": "TFSA"}))).await;
    assert_eq!(status, StatusCode::CONFLICT);

    for body in [
        json!({"account_id": id, "date": "2024-01-02", "kind": "DEPOSIT", "amount": "1000"}),
        json!({"account_id": id, "date": "2024-01-03", "kind": "BUY", "symbol": "vfv.to", "units": "10", "amount": "500"}),
    ] {
        let (status, body) = call(&app, Method::POST, "/api/transactions", &ada, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, _) = call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": id, "date": "2024-01-03", "kind": "BUY", "amount": "500"}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "a buy without a symbol is refused");

    sqlx::query("INSERT INTO prices (symbol, date, close) VALUES ('VFV.TO', '2024-01-04', 60)").execute(&db).await.unwrap();
    let (_, h) = call(&app, Method::GET, "/api/holdings", &ada, None).await;
    assert_eq!(h["cash_cents"], 50_000);
    assert_eq!(h["invested_cents"], 60_000);
    assert_eq!(h["gain_cents"], 10_000);
    assert_eq!(h["total_cents"], 110_000);
    assert_eq!(h["accounts"][0]["positions"][0]["symbol"], "VFV.TO");
    assert_eq!(h["prices_as_of"], "2024-01-04");

    // Bob sees nothing of Ada's and cannot write into or delete from her ledger.
    let (_, h) = call(&app, Method::GET, "/api/holdings", &bob, None).await;
    assert_eq!((h["total_cents"].as_i64(), h["accounts"].as_array().unwrap().len()), (Some(0), 0));
    let (status, _) = call(&app, Method::POST, "/api/transactions", &bob, Some(json!({"account_id": id, "date": "2024-01-02", "kind": "DEPOSIT", "amount": "5"}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, txns) = call(&app, Method::GET, "/api/transactions", &ada, None).await;
    let txn_id = txns[0]["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::DELETE, &format!("/api/transactions/{txn_id}"), &bob, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, Method::DELETE, &format!("/api/transactions/{txn_id}"), &ada, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn usd_holdings_are_converted_at_each_days_rate(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, acct) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "Margin", "kind": "NON_REG"}))).await;
    sqlx::query("INSERT INTO fx_rates (date, usd_cad) VALUES ('2024-01-02', 1.30), ('2024-06-03', 1.40)").execute(&db).await.unwrap();
    call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": acct["id"], "date": "2024-01-02", "kind": "BUY", "symbol": "SMH", "units": "2", "amount": "200", "currency": "USD"}))).await;
    sqlx::query("INSERT INTO prices (symbol, date, close) VALUES ('SMH', '2024-06-03', 150)").execute(&db).await.unwrap();

    let (_, h) = call(&app, Method::GET, "/api/holdings", &ada, None).await;
    assert_eq!(h["book_cents"], 26_000, "200 USD bought when the rate was 1.30");
    assert_eq!(h["accounts"][0]["positions"][0]["native_price"].as_str().unwrap().parse::<f64>().unwrap(), 150.0);
    let (_,matches) = call(&app, Method::GET, "/api/transactions?symbol=smh&start=2024-01-02&end=2024-01-02", &ada, None).await;
    assert_eq!(matches.as_array().unwrap().len(), 1);
    let (_,none) = call(&app, Method::GET, "/api/transactions?symbol=smh&end=2024-01-01", &ada, None).await;
    assert_eq!(none, json!([]));
    assert_eq!(h["invested_cents"], 42_000, "2 x 150 USD valued at today's 1.40");
}

// ── A stand-in for Questrade, Yahoo and the Bank of Canada ───────────────────

#[derive(Clone)]
struct Fake {
    base: String,
    /// How many times a token was exchanged. Token N is only accepted on exchange N.
    exchanges: Arc<AtomicUsize>,
    activities: Arc<Vec<Value>>,
    /// When set, activity requests fail the way Questrade reports a bad argument.
    broken: Arc<std::sync::atomic::AtomicBool>,
    /// A date Questrade's servers choke on: any window longer than three days that includes it times out.
    heavy: Arc<std::sync::RwLock<String>>,
}

async fn token(State(f): State<Fake>, Query(q): Query<Value>) -> Result<Json<Value>, StatusCode> {
    let n = f.exchanges.load(Ordering::SeqCst);
    if q["refresh_token"] != format!("r{n}") {
        return Err(StatusCode::BAD_REQUEST); // an already-used token, as the real service would reject
    }
    f.exchanges.store(n + 1, Ordering::SeqCst);
    Ok(Json(json!({"access_token": "a", "refresh_token": format!("r{}", n + 1), "api_server": format!("{}/", f.base), "expires_in": 1800})))
}

async fn activities(State(f): State<Fake>, Path(number): Path<String>, Query(q): Query<Value>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if f.broken.load(Ordering::SeqCst) {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"code": 1002, "message": "Invalid or malformed argument: startTime"}))));
    }
    let (from, to) = (&q["startTime"].as_str().unwrap()[..10], &q["endTime"].as_str().unwrap()[..10]);
    let heavy = f.heavy.read().unwrap().clone();
    let days = (to.parse::<chrono::NaiveDate>().unwrap() - from.parse::<chrono::NaiveDate>().unwrap()).num_days();
    if days > 3 && (from..=to).contains(&heavy.as_str()) {
        return Err((StatusCode::GATEWAY_TIMEOUT, Json(json!({"code": 1011, "message": "IQ Servers did not produce a response before timeout"}))));
    }
    // Questrade counts 31 calendar days in Toronto time. A window ending 23:59:59-05:00 spills into the next day in summer, so 30 dates is the most that always fits.
    if days > 29 {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"code": 1003, "message": "Argument length exceeds imposed limit"}))));
    }
    let hits: Vec<&Value> = f.activities.iter().filter(|a| a["_account"] == number && (from..=to).contains(&&a["tradeDate"].as_str().unwrap()[..10])).collect();
    Ok(Json(json!({ "activities": hits })))
}

async fn fake_services(activities_list: Vec<Value>) -> (Config, Fake) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fake = Fake { base: base.clone(), exchanges: Arc::new(AtomicUsize::new(0)), activities: Arc::new(activities_list), broken: Default::default(), heavy: Default::default() };
    let router = Router::new()
        .route("/oauth2/token", get(token))
        .route("/v1/accounts", get(|| async { Json(json!({"accounts": [{"number": "11112222", "type": "TFSA"}, {"number": "33334444", "type": "Margin"}]})) }))
        .route("/v1/accounts/{number}/activities", get(activities))
        .route(
            "/v8/finance/chart/{symbol}",
            get(|Path(symbol): Path<String>| async move {
                if symbol != "VFV.TO" {
                    return Err(StatusCode::NOT_FOUND);
                }
                Ok(Json(json!({"chart":{"result":[{"meta":{"currency":"CAD","longName":"Vanguard S&P 500 Index ETF","gmtoffset":-18000},"timestamp":[1704205800],"indicators":{"quote":[{"close":[60.0]}]}}]}})))
            }),
        )
        .route("/observations/FXUSDCAD/json", get(|| async { Json(json!({"observations":[{"d":"2024-01-02","FXUSDCAD":{"v":"1.3316"}}]})) }))
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (Config { questrade_login_url: base.clone(), yahoo_url: base.clone(), valet_url: base, ..config() }, fake)
}

fn recent(days_ago: i64) -> String {
    format!("{}T00:00:00.000000-05:00", chrono::Utc::now().date_naive() - chrono::Duration::days(days_ago))
}

#[sqlx::test(migrations = "../../migrations")]
async fn questrade_sync_imports_once_rotates_the_token_and_prices_holdings(db: PgPool) {
    let deposit = |d: i64| json!({"_account": "11112222", "tradeDate": recent(d), "type": "Deposits", "action": "CON", "netAmount": 500, "currency": "CAD", "description": "CONT 123"});
    let (cfg, fake) = fake_services(vec![
        deposit(400),
        deposit(400), // a second, real, identical deposit on the same day
        json!({"_account": "11112222", "tradeDate": recent(399), "type": "Trades", "action": "Buy", "symbol": "VFV.TO", "quantity": 10, "price": 50, "netAmount": -500, "currency": "CAD", "description": "VANGUARD"}),
        json!({"_account": "33334444", "tradeDate": recent(2), "type": "Trades", "action": "Buy", "symbol": "PENSIONX", "quantity": 4, "price": 25, "netAmount": -100, "currency": "CAD", "description": "FUND"}),
        json!({"_account": "33334444", "tradeDate": recent(2), "type": "FX conversion", "netAmount": 1}),
    ])
    .await;
    let app = app_with(db.clone(), cfg);
    let (uid, ada) = user(&db, "ada").await;

    let (status, r) = call(&app, Method::POST, "/api/questrade/connect", &ada, Some(json!({"refresh_token": "r0"}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!((r["accounts"].as_i64(), r["imported"].as_i64(), r["skipped"].as_i64()), (Some(2), Some(4), Some(0)));
    assert_eq!(r["market"]["symbols_ok"], 1);

    // The stored token is encrypted, and it is the rotated one: the next sync succeeds only with r1.
    let (enc,): (Vec<u8>,) = sqlx::query_as("SELECT refresh_token_enc FROM questrade_connections WHERE user_id = $1").bind(uid).fetch_one(&db).await.unwrap();
    assert!(!String::from_utf8_lossy(&enc).contains("r1"));
    let (status, r) = call(&app, Method::POST, "/api/questrade/sync", &ada, None).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!((r["imported"].as_i64(), fake.exchanges.load(Ordering::SeqCst)), (Some(0), 2), "a re-sync adds nothing");

    let (_, h) = call(&app, Method::GET, "/api/holdings", &ada, None).await;
    let accounts = h["accounts"].as_array().unwrap();
    assert_eq!((accounts[0]["kind"].as_str(), accounts[1]["kind"].as_str()), (Some("TFSA"), Some("NON_REG")));
    assert_eq!(accounts[0]["cash_cents"], 50_000, "both deposits kept, minus the buy");
    assert_eq!(accounts[0]["positions"][0]["name"], "Vanguard S&P 500 Index ETF");
    assert_eq!(accounts[0]["invested_cents"], 60_000, "10 units at the fetched close of 60");
    assert_eq!(accounts[1]["invested_cents"], 10_000, "no market feed: valued at the last buy price");

    let before = "2018-01-02";
    call(&app,Method::POST,"/api/transactions",&ada,Some(json!({"account_id":accounts[0]["id"],"date":before,"kind":"BUY","symbol":"VFV.TO","units":"1","amount":"25"}))).await;
    let (status,_) = call(&app, Method::POST, "/api/questrade/sync", &ada, None).await;
    assert_eq!(status,StatusCode::OK);
    let backfill: Vec<(String,String)> = sqlx::query_as("SELECT feed,since::text FROM market_history WHERE feed IN ('fx','security:VFV.TO') ORDER BY feed").fetch_all(&db).await.unwrap();
    assert_eq!(backfill.len(),2);
    assert!(backfill.iter().all(|(_,start)|start.as_str() <= before),"older imports expand both requested ranges: {backfill:?}");

    // The daily job syncs every connected user and survives being called by the scheduler.
    let job = axum::http::Request::builder().method(Method::POST).uri("/internal/daily").header("authorization", "Bearer s3cret").body(axum::body::Body::empty()).unwrap();
    let res = tower::ServiceExt::oneshot(app.clone(), job).await.unwrap();
    assert_eq!(common::body_json(res).await["brokerages_synced"], 1);

    let (_, s) = call(&app, Method::GET, "/api/questrade", &ada, None).await;
    assert_eq!((s["connected"].as_bool(), s["last_error"].is_null()), (Some(true), true));
    let (status, _) = call(&app, Method::DELETE, "/api/questrade", &ada, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_rejected_questrade_token_is_reported_and_not_kept(db: PgPool) {
    let (cfg, _) = fake_services(vec![]).await;
    let app = app_with(db.clone(), cfg);
    let (uid, ada) = user(&db, "ada").await;
    let (status, r) = call(&app, Method::POST, "/api/questrade/connect", &ada, Some(json!({"refresh_token": "wrong"}))).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(r["error"].as_str().unwrap().contains("rejected"));
    // The cleanup runs just after the response.
    for _ in 0..50 {
        let n: (i64,) = sqlx::query_as("SELECT count(*) FROM questrade_connections WHERE user_id = $1").bind(uid).fetch_one(&db).await.unwrap();
        if n.0 == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the rejected token was kept");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_first_sync_says_why_and_keeps_the_rotated_token(db: PgPool) {
    let (cfg, fake) = fake_services(vec![]).await;
    let app = app_with(db.clone(), cfg);
    let (uid, ada) = user(&db, "ada").await;
    fake.broken.store(true, Ordering::SeqCst);
    let (status, r) = call(&app, Method::POST, "/api/questrade/connect", &ada, Some(json!({"refresh_token": "r0"}))).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let error = r["error"].as_str().unwrap();
    assert!(error.contains("400") && error.contains("1002") && error.contains("startTime") && error.contains("activities"), "{error}");

    // r0 is spent. The token Questrade handed back must still be there, so a retry needs no new token.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let n: (i64,) = sqlx::query_as("SELECT count(*) FROM questrade_connections WHERE user_id = $1").bind(uid).fetch_one(&db).await.unwrap();
    assert_eq!(n.0, 1);
    fake.broken.store(false, Ordering::SeqCst);
    let (status, r) = call(&app, Method::POST, "/api/questrade/sync", &ada, None).await;
    assert_eq!((status, fake.exchanges.load(Ordering::SeqCst)), (StatusCode::OK, 2), "{r}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_stretch_questrade_times_out_on_is_fetched_in_smaller_pieces(db: PgPool) {
    let (cfg, fake) = fake_services(vec![json!({"_account": "11112222", "tradeDate": recent(400), "type": "Deposits", "action": "CON", "netAmount": 500, "currency": "CAD", "description": "CONT"})]).await;
    *fake.heavy.write().unwrap() = recent(400)[..10].to_string();
    let app = app_with(db.clone(), cfg);
    let (_, ada) = user(&db, "ada").await;
    let (status, r) = call(&app, Method::POST, "/api/questrade/connect", &ada, Some(json!({"refresh_token": "r0"}))).await;
    assert_eq!((status, r["imported"].as_i64()), (StatusCode::OK, Some(1)), "{r}");
}

// ── Activity files, for accounts the Questrade API cannot reach ──────────────

const EXPORT: &str = "Transaction Date,Settlement Date,Action,Symbol,Description,Quantity,Price,Gross Amount,Commission,Net Amount,Currency,Account #,Activity Type,Account Type\n\
2024-03-01 12:00:00 AM,2024-03-01 12:00:00 AM,CON,,Employer contribution,0,0,500,0,\"1,500.00\",CAD,55556666,Deposits,Group RRSP\n\
2024-03-05 12:00:00 AM,2024-03-07 12:00:00 AM,Buy,VFV.TO,VANGUARD S&P 500,4,112.5,-450,0,-450,CAD,55556666,Trades,Group RRSP\n\
2024-03-06 12:00:00 AM,2024-03-06 12:00:00 AM,,,Currency conversion,0,0,0,0,10,CAD,55556666,FX conversion,Group RRSP\n\
2024-03-08 12:00:00 AM,2024-03-08 12:00:00 AM,DEP,,Deposit,0,0,200,0,200,CAD,77778888,Deposits,Individual TFSA\n";

async fn upload(app: &Router, uri: &str, cookie: &str, file: &str) -> (StatusCode, Value) {
    use tower::ServiceExt;
    let res = app.clone().oneshot(common::req(Method::POST, uri, Some(cookie), Some(file))).await.unwrap();
    (res.status(), common::body_json(res).await)
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_activity_file_fills_accounts_the_api_cannot_reach(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;

    let (status, r) = upload(&app, "/api/questrade/import", &ada, EXPORT).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!((r["accounts"].as_i64(), r["imported"].as_i64(), r["unread"].as_i64()), (Some(2), Some(3), Some(1)), "the currency conversion is left out");

    let (_, accounts) = call(&app, Method::GET, "/api/accounts", &ada, None).await;
    assert_eq!((accounts[0]["name"].as_str(), accounts[0]["kind"].as_str()), (Some("Questrade Group RRSP 6666"), Some("RRSP")));
    assert_eq!(accounts[1]["kind"], "TFSA");
    let (_, h) = call(&app, Method::GET, "/api/holdings", &ada, None).await;
    assert_eq!(h["accounts"][0]["cash_cents"], 105_000, "1,500 in, 450 spent on the fund");

    // The same file again adds nothing.
    let (_, again) = upload(&app, "/api/questrade/import", &ada, EXPORT).await;
    assert_eq!((again["imported"].as_i64(), again["skipped"].as_i64()), (Some(0), Some(3)));

    // A file that names no account needs one picked, and it must be the caller's own.
    let bare = "Date,Action,Net Amount,Type\n2024-04-01,CON,100,Deposits\n";
    assert_eq!(upload(&app, "/api/questrade/import", &ada, bare).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let id = accounts[1]["id"].as_i64().unwrap();
    assert_eq!(upload(&app, &format!("/api/questrade/import?account_id={id}"), &bob, bare).await.0, StatusCode::NOT_FOUND);
    assert_eq!(upload(&app, &format!("/api/questrade/import?account_id={id}"), &ada, bare).await.1["imported"], 1);
    let manual = json!({"account_id":id,"date":"2024-08-03","kind":"DEPOSIT","amount":"125"});
    call(&app,Method::POST,"/api/transactions",&ada,Some(manual)).await;
    let file = "Date,Action,Net Amount,Type\n2024-08-03,CON,125,Deposits\n";
    let uri = format!("/api/questrade/import?account_id={id}");
    assert_eq!(upload(&app,&uri,&ada,file).await.1["imported"],0);
    let (_,rows) = call(&app,Method::GET,"/api/transactions",&ada,None).await;
    let matched = rows.as_array().unwrap().iter().find(|t| t["source"]=="manual+questrade").unwrap();
    let split = format!("/api/transactions/{}/split-match",matched["id"]);
    assert_eq!(call(&app,Method::POST,&split,&bob,None).await.0,StatusCode::NOT_FOUND);
    assert_eq!(call(&app,Method::POST,&split,&ada,None).await.0,StatusCode::NO_CONTENT);
    assert_eq!(upload(&app,&uri,&ada,file).await.1["imported"],0);
    let (_,rows) = call(&app,Method::GET,"/api/transactions",&ada,None).await;
    assert_eq!(rows.as_array().unwrap().iter().filter(|t|t["date"]=="2024-08-03").count(),2);
    assert_eq!(upload(&app, "/api/questrade/import", &ada, "hello,world\n").await.0, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test]
fn an_excel_export_reads_the_same_as_csv() {
    let rows = stash_server::questrade::file_rows(include_bytes!("fixtures/activity.xlsx")).unwrap();
    assert_eq!(rows[1][0], "2025-03-04", "Excel date cells become plain dates");
    let (accounts, unread) = stash_server::questrade::parse_export(&rows).unwrap();
    assert_eq!((accounts.len(), accounts[0].number.as_str(), accounts[0].label.as_str(), unread), (1, "99000011", "Group RRSP", 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn old_transfers_remain_reachable_and_future_cash_waits(db: PgPool) {
    let app=test_app(db.clone());
    let (uid,cookie)=user(&db,"ada").await;
    let (_,acct)=call(&app,Method::POST,"/api/accounts",&cookie,Some(json!({"name":"RESP","kind":"RESP"}))).await;
    let id=acct["id"].as_i64().unwrap();
    sqlx::query("INSERT INTO transactions(user_id,account_id,date,kind,amount_cents,room_treatment)
        SELECT $1,$2,'2024-01-01','DEPOSIT',100,CASE WHEN i=1 THEN 'review' ELSE 'cash' END FROM generate_series(1,501) i")
        .bind(uid).bind(id).execute(&db).await.unwrap();
    let (_,page)=call(&app,Method::GET,"/api/transactions",&cookie,None).await;
    let last=page.as_array().unwrap().last().unwrap();
    let (_,older)=call(&app,Method::GET,&format!("/api/transactions?before=2024-01-01&id={}",last["id"]),&cookie,None).await;
    let (_,review)=call(&app,Method::GET,"/api/transactions?review=true",&cookie,None).await;
    assert_eq!(review,older);
    assert_eq!(review.as_array().unwrap().len(),1);
    call(&app,Method::POST,"/api/transactions",&cookie,Some(json!({"account_id":id,"kind":"DEPOSIT","amount":"500","date":"2099-01-02"}))).await;
    let (_,h)=call(&app,Method::GET,"/api/holdings",&cookie,None).await;
    assert_eq!(h["total_cents"],50_100);
}

#[sqlx::test(migrations = "../../migrations")]
async fn repeated_import_reconciles_signed_transfers_and_keeps_user_classification(db: PgPool) {
    let app = test_app(db.clone());
    let (uid,cookie) = user(&db,"ada").await;
    let (_,acct) = call(&app,Method::POST,"/api/accounts",&cookie,Some(json!({"name":"TFSA","kind":"TFSA"}))).await;
    let id = acct["id"].as_i64().unwrap();
    let old: i64 = sqlx::query_scalar("INSERT INTO transactions(user_id,account_id,date,kind,amount_cents,source,fingerprint,notes)
        VALUES ($1,$2,'2024-08-01','DEPOSIT',50000,'questrade','2024-08-01|DEPOSIT|50000||||Transfer','Transfer') RETURNING id")
        .bind(uid).bind(id).fetch_one(&db).await.unwrap();
    let file = "Date,Action,Description,Net Amount,Currency,Activity Type\n2024-08-01,,Transfer,-500,CAD,Transfers\n2024-08-01,,Transfer,500,CAD,Transfers";
    let uri = format!("/api/questrade/import?account_id={id}");
    let (status,r) = upload(&app,&uri,&cookie,file).await;
    assert_eq!((status,r["imported"].as_i64()),(StatusCode::OK,Some(1)),"{r}");
    let (_,rows) = call(&app,Method::GET,"/api/transactions",&cookie,None).await;
    let repaired = rows.as_array().unwrap().iter().find(|r| r["id"] == old).unwrap();
    assert_eq!(repaired["kind"],"WITHDRAWAL");
    assert_eq!(repaired["room_treatment"],"cash");
    call(&app,Method::PUT,&format!("/api/transactions/{old}/room-treatment"),&cookie,Some(json!({"treatment":"direct"}))).await;
    assert_eq!(upload(&app,&uri,&cookie,file).await.1["imported"],0);
    let (_,rows) = call(&app,Method::GET,"/api/transactions",&cookie,None).await;
    assert!(rows.as_array().unwrap().iter().any(|r|r["id"]==old && r["room_treatment"]=="direct"));
    call(&app,Method::PUT,&format!("/api/transactions/{old}/employer"),&cookie,Some(json!({"employer":true}))).await;
    let (_,rows) = call(&app,Method::GET,"/api/transactions",&cookie,None).await;
    assert!(rows.as_array().unwrap().iter().any(|r|r["id"]==old && r["employer"]==true));
    let (_,h) = call(&app,Method::GET,"/api/holdings",&cookie,None).await;
    assert_eq!(h["total_cents"],0);
}
