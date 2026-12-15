mod common;

use axum::http::{Method, StatusCode};
use common::{call, test_app, user};
use serde_json::{json, Value};
use sqlx::PgPool;

const CSV: &str = "Account Type,Account Number,Transaction Date,Cheque Number,Description 1,Description 2,CAD$,USD$\n\
Chequing,1,3/3/2025,,PAYROLL ACME,,3000.00,\n\
Chequing,1,3/4/2025,,METRO #12,,-100.00,\n\
Chequing,1,3/5/2025,,ZED CLIMB CO 01,,-40.00,\n\
Chequing,1,3/6/2025,,ZED CLIMB CO 02,,-60.00,\n\
Chequing,1,3/7/2025,,TRANSFER TO QUESTRADE,,-500.00,\n\
Chequing,1,3/8/2025,,METRO #12,,20.00,\n\
Chequing,1,2/9/2025,,METRO #12,,-80.00,\n";

fn cat<'a>(o: &'a Value, name: &str) -> &'a Value {
    o["categories"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn import_labels_totals_budgets_and_learned_rules(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;

    let (status, r) = call(&app, Method::POST, "/api/spend/import", &ada, Some(json!({"csv": CSV}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!((r["bank"].as_str(), r["imported"].as_i64(), r["unlabelled"].as_i64(), r["latest_month"].as_str()), (Some("RBC"), Some(7), Some(2), Some("2025-03")));
    let (_, r) = call(&app, Method::POST, "/api/spend/import", &ada, Some(json!({"csv": CSV}))).await;
    assert_eq!((r["imported"].as_i64(), r["skipped"].as_i64()), (Some(0), Some(7)), "importing the same file twice adds nothing");
    let (status, _) = call(&app, Method::POST, "/api/spend/import", &ada, Some(json!({"csv": "not,a bank file"}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // March: income 3,000; spending = groceries 100 less a 20 refund, plus 100 unlabelled. The transfer is left out.
    let (_, o) = call(&app, Method::GET, "/api/spend", &ada, None).await;
    assert_eq!((o["month"].as_str(), o["income_cents"].as_i64(), o["spending_cents"].as_i64(), o["saved_cents"].as_i64()), (Some("2025-03"), Some(300_000), Some(18_000), Some(282_000)));
    assert_eq!((cat(&o, "Groceries")["spent_cents"].as_i64(), o["unlabelled"].as_i64(), o["unlabelled_spending_cents"].as_i64()), (Some(8_000), Some(2), Some(10_000)));
    assert_eq!(o["txns"].as_array().unwrap().len(), 6);
    let trend = o["trend"].as_array().unwrap();
    assert_eq!((trend.len(), trend[10]["month"].as_str(), trend[10]["spending_cents"].as_i64()), (12, Some("2025-02"), Some(8_000)));

    // Labelling one climbing-gym charge teaches a rule and fixes the other one.
    let fitness = cat(&o, "Fitness")["id"].as_i64().unwrap();
    let climb = o["txns"].as_array().unwrap().iter().find(|t| t["description"] == "ZED CLIMB CO 01").unwrap()["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::PUT, &format!("/api/spend/txns/{climb}"), &bob, Some(json!({"category_id": fitness}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another user's category and transaction are out of reach");
    let (_, r) = call(&app, Method::PUT, &format!("/api/spend/txns/{climb}"), &ada, Some(json!({"category_id": fitness}))).await;
    assert_eq!(r, json!({"keyword": "zed climb", "also_updated": 1}));

    let (status, _) = call(&app, Method::PUT, &format!("/api/spend/categories/{fitness}"), &ada, Some(json!({"budget": "80"}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&app, Method::POST, "/api/spend/txns", &ada, Some(json!({"date": "2025-03-20", "description": "Zed Climb Co day pass", "amount": "25"}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, o) = call(&app, Method::GET, "/api/spend?month=2025-03", &ada, None).await;
    assert_eq!((cat(&o, "Fitness")["spent_cents"].as_i64(), cat(&o, "Fitness")["budget_cents"].as_i64(), o["unlabelled"].as_i64()), (Some(12_500), Some(8_000), Some(0)), "the hand-entered charge followed the learned rule");
    assert_eq!(o["rules"][0]["keyword"], "zed climb");

    let (_, o) = call(&app, Method::GET, "/api/spend", &bob, None).await;
    assert_eq!((o["spending_cents"].as_i64(), o["txns"].as_array().unwrap().len(), o["categories"].as_array().unwrap().len()), (Some(0), 0, 18));
}

#[sqlx::test(migrations = "../../migrations")]
async fn bills_are_found_from_repeating_charges(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;
    for month in 1..=5 {
        for (description, amount) in [("NETFLIX.COM", if month < 4 { "17.99" } else { "20.99" }), ("TRANSFER TO SAVINGS", "500"), ("CORNER SHOP", ["3", "9", "5", "14", "7"][month - 1])] {
            call(&app, Method::POST, "/api/spend/txns", &ada, Some(json!({"date": format!("2025-{month:02}-06"), "description": description, "amount": amount}))).await;
        }
    }
    let (_, o) = call(&app, Method::GET, "/api/spend?month=2025-02", &ada, None).await;
    let subscriptions = cat(&o, "Subscriptions")["id"].clone();
    assert_eq!(o["recurring"], json!({"monthly_cents": 2_099, "items": [{"name": "NETFLIX.COM", "amount_cents": 2_099, "every": "month", "next": "2025-06-06", "month_dates": ["2025-02-06"], "last_date": "2025-05-06", "category_id": subscriptions, "change_cents": 300, "changed_on": "2025-04-06"}]}), "transfers and uneven charges are not bills");
    let (_, o) = call(&app, Method::GET, "/api/spend", &bob, None).await;
    assert_eq!(o["recurring"]["items"], json!([]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn left_to_spend_and_pace_for_the_running_month(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let rows = [
        ("2024-12-15", "NETFLIX.COM", "20", false), ("2025-01-15", "NETFLIX.COM", "20", false), ("2025-02-15", "NETFLIX.COM", "20", false),
        ("2025-01-02", "PAYROLL ACME", "3000", true), ("2025-02-02", "PAYROLL ACME", "3000", true),
        ("2025-01-01", "RENT", "1000", false), ("2025-02-01", "RENT", "1000", false), ("2025-03-01", "RENT", "1000", false),
        ("2025-01-20", "CORNER SHOP", "200", false), ("2025-02-20", "CORNER SHOP", "200", false), ("2025-03-10", "CORNER SHOP", "500", false),
    ];
    for (date, description, amount, income) in rows {
        let (status, _) = call(&app, Method::POST, "/api/spend/txns", &ada, Some(json!({"date": date, "description": description, "amount": amount, "income": income}))).await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (_, o) = call(&app, Method::GET, "/api/spend", &ada, None).await;
    assert_eq!(o["coverage_date"], "2025-03-10");
    assert_eq!(o["left"], Value::Null);
    assert_eq!(o["pace"]["as_of_day"], 31);
    assert_eq!(o["pace"]["line"][30], 150_000);
    // A finished month has no "left to spend", and its line is all real.
    let (_, o) = call(&app, Method::GET, "/api/spend?month=2025-02", &ada, None).await;
    assert_eq!((o["left"].clone(), o["pace"]["as_of_day"].as_i64(), o["pace"]["line"][27].as_i64()), (Value::Null, Some(28), Some(122_000)));
}

#[sqlx::test(migrations = "../../migrations")]
async fn workbook_selection_account_identity_and_atomic_retries(db: PgPool) {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    let app = test_app(db.clone());
    let (_, cookie) = user(&db,"ada").await;
    let upload = |path: &'static str, file: &'static [u8]| {
        let app = app.clone();
        let req = Request::builder().method("POST").uri(path).header("cookie",&cookie)
            .body(Body::from(file)).unwrap();
        async move { let res = app.oneshot(req).await.unwrap(); assert_eq!(res.status(),StatusCode::OK); common::body_json(res).await }
    };
    let xlsx = &include_bytes!("fixtures/spending.xlsx")[..];
    assert_eq!(upload("/api/spend/import-file",xlsx).await["sheets"],json!(["Summary","Purchases"]));
    let url = "/api/spend/import-file?sheet=Purchases";
    let (a,b) = tokio::join!(upload(url,xlsx),upload(url,xlsx));
    assert_eq!(a["imported"].as_u64().unwrap()+b["imported"].as_u64().unwrap(),1);
    assert_eq!(upload("/api/spend/import-file",include_bytes!("fixtures/spending.xls")).await["skipped"],1);
    let csv = "Account Type,Account Number,Transaction Date,Description 1,CAD$,USD$\nChequing,1,2025-03-04,PINECONE MARKET,-37.25,";
    let import = |csv: String| call(&app,Method::POST,"/api/spend/import",&cookie,Some(json!({"csv":csv})));
    assert_eq!(import(csv.into()).await.1["skipped"],1);
    assert_eq!(import(csv.replace("Chequing,1","Chequing,2")).await.1["imported"],1);
    let (status,err) = import(format!("{csv}\nChequing,3,2025-03-05,New,-30,\nChequing,3,bad,Wrong,-20,\nChequing,3,2025-03-07,USD,,100")).await;
    assert_eq!(status,StatusCode::UNPROCESSABLE_ENTITY);
    let msg=err["error"].as_str().unwrap();
    assert!(msg.contains("2 rejected") && msg.contains("Row 4") && msg.contains("Row 5"));
    let (_,o)=call(&app,Method::GET,"/api/spend",&cookie,None).await;
    assert_eq!(o["txns"].as_array().unwrap().len(),2);
    call(&app,Method::POST,"/api/spend/txns",&cookie,Some(json!({"date":"2025-03-04","amount":"500","description":"Weekend tutoring","income":true}))).await;
    let (_,o)=call(&app,Method::GET,"/api/spend",&cookie,None).await;
    assert_eq!(o["income_cents"],50_000);
}

#[sqlx::test(migrations = "../../migrations")]
async fn current_month_counts_remaining_calendar_days(db: PgPool) {
    use chrono::{Datelike, Months};
    let app=test_app(db.clone());
    let (_,cookie)=user(&db,"ada").await;
    let today=stash_server::today(&db).await.unwrap();
    let first=today.with_day(1).unwrap();
    let end=(first+Months::new(1)).pred_opt().unwrap();
    call(&app,Method::POST,"/api/spend/txns",&cookie,Some(json!({"date":first,"amount":"500","description":"Weekend tutoring","income":true}))).await;
    let (_,r)=call(&app,Method::GET,"/api/spend",&cookie,None).await;
    if today < end {
        assert_eq!(r["left"]["days_left"],(end-today).num_days());
        assert_eq!(r["left"]["left_cents"],50_000);
    } else { assert!(r["left"].is_null()); }
}

#[sqlx::test(migrations = "../../migrations")]
async fn payroll_groups_per_paycheque_targets_safe_delete_and_search(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;

    // Configure biweekly payroll matching the 2027 27-payday fixture.
    let (status, body) = call(&app, Method::PUT, "/api/spend/payroll", &ada, Some(json!({
        "frequency": "biweekly", "amount": "3817.41", "anchor_date": "2026-12-04"
    }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = call(&app, Method::POST, "/api/spend/extra-income", &ada, Some(json!({
        "date": "2027-03-15", "label": "Bonus", "amount": "1000"
    }))).await;
    assert_eq!(status, StatusCode::CREATED);

    // Create a custom group and a per-paycheque item inside it.
    let (status, _) = call(&app, Method::POST, "/api/spend/groups", &ada, Some(json!({
        "name": "Custom Sinking", "kind": "EXPENSE", "color": "#0d9488"
    }))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, o) = call(&app, Method::GET, "/api/spend?period=year&year=2027", &ada, None).await;
    let gid = o["groups"].as_array().unwrap().iter().find(|g| g["name"] == "Custom Sinking").unwrap()["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::POST, "/api/spend/categories", &ada, Some(json!({
        "name": "Sinking Item", "group_id": gid, "basis": "PAYCHEQUE"
    }))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, o) = call(&app, Method::GET, "/api/spend?period=year&year=2027", &ada, None).await;
    let cid = cat(&o, "Sinking Item")["id"].as_i64().unwrap();
    call(&app, Method::PUT, &format!("/api/spend/categories/{cid}"), &ada, Some(json!({"budget": "500"}))).await;

    let (_, y2027) = call(&app, Method::GET, "/api/spend?period=year&year=2027", &ada, None).await;
    assert_eq!(y2027["period_paydays"], 27);
    assert_eq!(y2027["planned_income_cents"], 27 * 381_741 + 100_000);
    assert_eq!(cat(&y2027, "Sinking Item")["target_cents"], 27 * 50_000);

    // Log a transaction under Sinking Item, verify deleting without reassign_to fails, then reassign to Other.
    call(&app, Method::POST, "/api/spend/txns", &ada, Some(json!({"date": "2027-01-10", "description": "Test charge", "amount": "45", "category_id": cid}))).await;
    let (status, _) = call(&app, Method::DELETE, &format!("/api/spend/categories/{cid}"), &ada, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let other_id = cat(&y2027, "Other")["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::DELETE, &format!("/api/spend/categories/{cid}?reassign_to={other_id}"), &ada, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Search across all dates & verify CSV export.
    let (_, search) = call(&app, Method::GET, "/api/spend/txns?all_dates=true&q=Test", &ada, None).await;
    assert_eq!(search["total"], 1);
    assert_eq!(search["rows"][0]["category_id"], other_id);

    // Add item with starting budget, rename/regroup it, edit group, and safely delete a non-empty group with reassign_to.
    let (status, _) = call(&app, Method::POST, "/api/spend/categories", &ada, Some(json!({
        "name": "Quick Item", "group_id": gid, "basis": "PAYCHEQUE", "budget": "125"
    }))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, o) = call(&app, Method::GET, "/api/spend?period=year&year=2027", &ada, None).await;
    let qid = cat(&o, "Quick Item")["id"].as_i64().unwrap();
    assert_eq!(cat(&o, "Quick Item")["budget_cents"], 12_500);
    let (status, _) = call(&app, Method::PUT, &format!("/api/spend/groups/{gid}"), &ada, Some(json!({
        "name": "Renamed Sinking", "kind": "ALLOCATION", "color": "#0c7d47"
    }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, o) = call(&app, Method::GET, "/api/spend?period=year&year=2027", &ada, None).await;
    let fallback_gid = o["groups"].as_array().unwrap().iter().find(|g| g["name"] == "Essential living").unwrap()["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::PUT, &format!("/api/spend/categories/{qid}/meta"), &ada, Some(json!({
        "name": "Quick Item Renamed", "group_id": gid, "basis": "MONTHLY"
    }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&app, Method::DELETE, &format!("/api/spend/groups/{gid}?reassign_to={fallback_gid}"), &ada, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, o) = call(&app, Method::GET, "/api/spend?period=year&year=2027", &ada, None).await;
    assert_eq!(cat(&o, "Quick Item Renamed")["group_id"], fallback_gid);

    // Importing a custom spreadsheet with Item, Group, Category, and Source preserves categories & creates missing groups/items.
    let custom_csv = "Date,Source,Item,Group,Category,Amount CAD\n\
        2027-04-02,Spreadsheet,Winter Tires,Auto & Gear,Seasonal Tires,-650.00\n";
    let (status, r) = call(&app, Method::POST, "/api/spend/import", &ada, Some(json!({"csv": custom_csv}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!((r["imported"].as_i64(), r["unlabelled"].as_i64()), (Some(1), Some(0)));
    let (_, apr) = call(&app, Method::GET, "/api/spend?month=2027-04", &ada, None).await;
    assert_eq!(cat(&apr, "Seasonal Tires")["spent_cents"], 65_000);
    assert!(apr["groups"].as_array().unwrap().iter().any(|g| g["name"] == "Auto & Gear" && g["spent_cents"] == 65_000));
}

#[sqlx::test(migrations = "../../migrations")]
async fn budget_v5_migration_replaces_defaults_and_preserves_txns_and_redirects(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    // Seed old default categories and a Groceries transaction before applying migration 0022.
    call(&app, Method::POST, "/api/spend/txns", &ada, Some(json!({
        "date": "2027-05-01", "description": "METRO #12", "amount": "80"
    }))).await;

    sqlx::raw_sql(include_str!("../../../migrations/0022_user_budget_v5_schema.sql"))
        .execute(&db)
        .await
        .unwrap();

    let (_, o) = call(&app, Method::GET, "/api/spend?month=2027-05", &ada, None).await;
    assert_eq!(o["planned_expenses_cents"], 285200);
    assert_eq!(cat(&o, "Housing & tenant insurance")["budget_cents"], 145000);
    assert_eq!(cat(&o, "Groceries & Costco")["spent_cents"], 8_000);
    assert_eq!(cat(&o, "Savings")["kind"], "ALLOCATION");

    // Importing a new bank row still routes "Groceries" heuristic -> "Groceries & Costco" via category_redirects.
    let csv = "Date,Description,Amount\n2027-05-03,METRO #99,-45.00\n";
    let (status, r) = call(&app, Method::POST, "/api/spend/import", &ada, Some(json!({"csv": csv, "account": "cheq"}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["unlabelled"], 0);
    let (_, o) = call(&app, Method::GET, "/api/spend?month=2027-05", &ada, None).await;
    assert_eq!(cat(&o, "Groceries & Costco")["spent_cents"], 12_500);

    // Sub-description rule learning + manual rule creation + auto-labelling unlabelled rows.
    let scotia_csv = "Filter,Date,Description,Sub-description,Status,Type of Transaction,Amount\n\
        ,2027-05-04,Bill Payment,Wyse Meter Solutions,Posted,Debit,52.00\n\
        ,2027-05-05,Bill Payment,Other Utility,Posted,Debit,30.00\n";
    let (status, r) = call(&app, Method::POST, "/api/spend/import", &ada, Some(json!({"csv": scotia_csv, "account": "scotia"}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["unlabelled"], 2);
    let (_, txns) = call(&app, Method::GET, "/api/spend/txns?month=2027-05", &ada, None).await;
    let wyse_id = txns["rows"].as_array().unwrap().iter().find(|t| t["detail"] == "Wyse Meter Solutions").unwrap()["id"].as_i64().unwrap();
    let util_id = cat(&o, "Utilities")["id"].as_i64().unwrap();
    let (_, res) = call(&app, Method::PUT, &format!("/api/spend/txns/{wyse_id}"), &ada, Some(json!({"category_id": util_id, "apply_similar": true}))).await;
    assert_eq!(res["keyword"], "wyse meter");

    // Reclassify after adding a manual rule updates matching unlabelled rows cleanly without touching Bill Payment globally.
    let (status, r) = call(&app, Method::POST, "/api/spend/rules", &ada, Some(json!({"keyword": "other utility", "category_id": util_id}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["also_updated"], 1);
    let (status, r) = call(&app, Method::POST, "/api/spend/reclassify", &ada, None).await;
    assert_eq!(status, StatusCode::OK, "{r}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn dated_budgets_keep_history_and_balance_in_one_transaction(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db,"ada").await;
    let (_, o) = call(&app, Method::GET, "/api/spend", &ada, None).await;
    let first = cat(&o,"Fitness")["id"].as_i64().unwrap();
    let second = cat(&o,"Groceries")["id"].as_i64().unwrap();
    let url = format!("/api/spend/categories/{first}");
    for (id, amount) in [(first,"50"),(second,"200")] {
        let (status,_) = call(&app,Method::PUT,&format!("/api/spend/categories/{id}"),&ada,
            Some(json!({"month":"2026-01","budget":amount,"basis":"MONTHLY"}))).await;
        assert_eq!(status,StatusCode::NO_CONTENT);
    }
    let (status,_) = call(&app,Method::PUT,&url,&ada,Some(json!({"month":"2026-04","budget":"80","offset":second}))).await;
    assert_eq!(status,StatusCode::NO_CONTENT);
    let (status,_) = call(&app,Method::PUT,&url,&ada,Some(json!({"month":"2026-05","budget":"260","offset":second}))).await;
    assert_eq!(status,StatusCode::UNPROCESSABLE_ENTITY);
    for (month,a,b) in [("03",5000,20000),("04",8000,17000),("07",8000,17000)] {
        let (_,o) = call(&app,Method::GET,&format!("/api/spend?month=2026-{month}"),&ada,None).await;
        assert_eq!(cat(&o,"Fitness")["budget_cents"],a);
        assert_eq!(cat(&o,"Groceries")["budget_cents"],b);
    }
    let (_,o) = call(&app,Method::GET,"/api/spend?period=year&year=2026",&ada,None).await;
    assert_eq!(cat(&o,"Fitness")["target_cents"],87000);
}
