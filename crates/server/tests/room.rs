mod common;

use axum::http::{Method, StatusCode};
use common::{call, test_app, user};
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrations = "../../migrations")]
async fn room_follows_the_ledger_settings_and_employer_flag(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;

    let (_, r) = call(&app, Method::GET, "/api/room", &ada, None).await;
    assert_eq!(r["configured"], false);

    let settings = json!({"base_year": 2025, "tfsa": "20000", "fhsa_yearly": "16000", "fhsa_lifetime": "40000", "rrsp": "40000", "gross_income": "130000", "marginal_tax_rate": "0.43", "employer_dcpp": "0"});
    let (status, body) = call(&app, Method::PUT, "/api/room/settings", &ada, Some(settings)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = call(&app, Method::PUT, "/api/room/settings", &ada, Some(json!({"base_year": 2025, "tfsa": "-1", "fhsa_yearly": "0", "fhsa_lifetime": "0", "rrsp": "0", "gross_income": "0", "marginal_tax_rate": "0.4", "employer_dcpp": "0"}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let mut ids = std::collections::HashMap::new();
    for kind in ["TFSA", "RRSP", "FHSA"] {
        let (_, a) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": kind, "kind": kind}))).await;
        ids.insert(kind, a["id"].as_i64().unwrap());
    }
    for (kind, date, tx, amount) in [
        ("TFSA", "2025-06-01", "DEPOSIT", "2000"),
        ("TFSA", "2025-07-01", "WITHDRAWAL", "1000"),
        ("FHSA", "2025-03-01", "DEPOSIT", "8000"),
        ("RRSP", "2025-03-01", "DEPOSIT", "10000"),
        ("RRSP", "2025-06-01", "DEPOSIT", "5000"),
        ("RRSP", "2026-02-01", "DEPOSIT", "3000"), // counts toward 2025
    ] {
        let (status, body) = call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": ids[kind], "date": date, "kind": tx, "amount": amount}))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let (_, r) = call(&app, Method::GET, "/api/room?year=2025", &ada, None).await;
    let s = &r["summary"];
    assert_eq!(s["tfsa"], json!({"room": 2_000_000, "used": 200_000, "remaining": 1_800_000}));
    assert_eq!(s["fhsa_yearly"]["remaining"], 800_000);
    assert_eq!(s["rrsp"], json!({"room": 4_000_000, "used": 1_500_000, "remaining": 2_500_000}));
    assert_eq!(r["claim"]["refund"], 1_118_000); // (8,000 + 18,000) x 43%
    assert_eq!(r["rrsp_deposits"].as_array().unwrap().len(), 4, "three RRSP deposits and the FHSA one");

    // Marking the June deposit as employer-paid keeps the room used but drops it from the refund.
    let june = r["rrsp_deposits"].as_array().unwrap().iter().find(|d| d["date"] == "2025-06-01").unwrap()["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::PUT, &format!("/api/transactions/{june}/employer"), &bob, Some(json!({"employer": true}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another user cannot flag it");
    let (status, _) = call(&app, Method::PUT, &format!("/api/transactions/{june}/employer"), &ada, Some(json!({"employer": true}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, r) = call(&app, Method::GET, "/api/room?year=2025", &ada, None).await;
    assert_eq!(r["summary"]["rrsp"]["used"], 1_500_000);
    assert_eq!(r["claim"]["refund"], 903_000, "5,000 came in untaxed, so it nets off the claim");
    let y2025 = r["years"].as_array().unwrap().iter().find(|y| y["year"] == 2025).unwrap();
    assert_eq!((y2025["rrsp"].as_i64(), y2025["pension"].as_i64()), (Some(1_500_000), Some(0)), "by calendar year: the employer's 5,000 into the RRSP is listed as RRSP, not as pension");

    // 2026: TFSA 20,000 - 2,000 + 1,000 back + 7,000 new; RRSP 40,000 - 18,000 + 18% of income (under the cap).
    let (_, r) = call(&app, Method::GET, "/api/room?year=2026", &ada, None).await;
    assert_eq!(r["summary"]["tfsa"]["room"], 2_600_000);
    assert_eq!(r["summary"]["rrsp"]["room"], 2_500_000 + 2_340_000);

    // A per-year override changes what 2025 earns for 2026.
    let (status, body) = call(&app, Method::PUT, "/api/room/overrides/2025", &ada, Some(json!({"gross_income": "100000"}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, r) = call(&app, Method::GET, "/api/room?year=2026", &ada, None).await;
    assert_eq!(r["summary"]["rrsp"]["room"], 2_500_000 + 1_800_000);

    // Counted from their first year, the TFSA and FHSA include what went in before the starting year.
    let counted = json!({"base_year": 2026, "tfsa": "0", "fhsa_yearly": "0", "fhsa_lifetime": "40000", "rrsp": "40000", "gross_income": "130000", "marginal_tax_rate": "0.43", "employer_dcpp": "0", "tfsa_since": 2024, "fhsa_since": 2025, "tfsa_before": "500"});
    let (status, _) = call(&app, Method::PUT, "/api/room/settings", &ada, Some(json!({"base_year": 2026, "tfsa": "0", "fhsa_yearly": "0", "fhsa_lifetime": "0", "rrsp": "0", "gross_income": "0", "marginal_tax_rate": "0.4", "employer_dcpp": "0", "fhsa_since": 2020}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "there was no FHSA in 2020");
    let (status, body) = call(&app, Method::PUT, "/api/room/settings", &ada, Some(counted)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, r) = call(&app, Method::GET, "/api/room?year=2026", &ada, None).await;
    assert_eq!(r["summary"]["fhsa_lifetime"], json!({"room": 4_000_000, "used": 800_000, "remaining": 3_200_000}), "the 2025 deposit counts");
    assert_eq!(r["summary"]["tfsa"]["room"], 2_100_000 - 50_000 - 200_000 + 100_000, "three years of 7,000, less what went in");
    let (_, r) = call(&app, Method::GET, "/api/room?year=2025", &ada, None).await;
    assert_eq!((r["tracked"].as_bool(), r["tracked_tfsa"].as_bool(), r["tracked_fhsa"].as_bool(), r["summary"]["tfsa"]["room"].as_i64(), r["summary"]["fhsa_yearly"]["room"].as_i64()), (Some(false), Some(true), Some(true), Some(1_350_000), Some(800_000)));

    let (_, r) = call(&app, Method::GET, "/api/room", &bob, None).await;
    assert_eq!(r["configured"], false, "settings are per user");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_plan_follows_the_brackets_and_can_be_tried_saved_and_compared(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;
    let settings = |province: &str, order: &str| json!({"base_year": 2025, "tfsa": "20000", "fhsa_yearly": "8000", "fhsa_lifetime": "40000", "rrsp": "40000", "gross_income": "130000", "marginal_tax_rate": "0.43", "employer_dcpp": "0", "province": province, "pay_periods": 26, "plan_per_pay": "1000", "fill_order": order});
    for (bad, order) in [("XX", "FHSA,RRSP,TFSA"), ("ON", "FHSA,FHSA,TFSA")] {
        let (status, _) = call(&app, Method::PUT, "/api/room/settings", &ada, Some(settings(bad, order))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (status, body) = call(&app, Method::PUT, "/api/room/settings", &ada, Some(settings("ON", "FHSA,RRSP,TFSA"))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for (kind, date, amount) in [("FHSA", "2025-03-01", "8000"), ("RRSP", "2025-04-01", "12000")] {
        let (_, a) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": kind, "kind": kind}))).await;
        call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": a["id"], "date": date, "kind": "DEPOSIT", "amount": amount}))).await;
    }

    // 2025: 20,000 deducted from 130,000 crosses three Ontario brackets, so the refund is less than 43% of it.
    let (_, r) = call(&app, Method::GET, "/api/room?year=2025&extra=5000", &ada, None).await;
    let near = |v: &serde_json::Value, cents: i64| (v.as_i64().unwrap() - cents).abs() <= 10;
    assert_eq!(r["tax"]["slices"].as_array().unwrap().iter().map(|s| s["cents"].as_i64().unwrap()).collect::<Vec<_>>(), vec![1_295_500, 523_100, 181_400]);
    assert!(near(&r["claim"]["refund"], 822_160), "{}", r["claim"]["refund"]);
    assert!(near(&r["what_if"]["refund_more_cents"], 162_738) && near(&r["what_if"]["cost_cents"], 337_262), "{}", r["what_if"]);
    assert_eq!((r["months"].as_array().unwrap().len(), r["months"][2]["fhsa"].as_i64(), r["months"][3]["rrsp"].as_i64(), r["months"][13]["month"].as_str()), (14, Some(800_000), Some(1_200_000), Some("2026-02")));
    assert_eq!((r["years"][0]["year"].as_i64(), r["years"][0]["kind"].as_str(), r["years"][0]["total"].as_i64(), r["years"][0]["left"]["rrsp"].as_i64(), r["totals"]["total"].as_i64()), (Some(2025), Some("actual"), Some(2_000_000), Some(2_800_000), Some(2_000_000)));

    // Nothing saved yet: the plan is the old settings as a job and a paycheque deposit, projected two years past this one, with a fixed target for each year it covers.
    let (_, r) = call(&app, Method::GET, "/api/room", &ada, None).await;
    let (this_year, base) = (r["this_year"].as_i64().unwrap(), r["scenario"].clone());
    assert_eq!((r["plan_id"].is_null(), r["trying"].as_bool(), base["jobs"][0]["salary_cents"].as_i64(), base["deposits"][0]["amount"]["cents"].as_i64(), base["order"].clone()), (true, Some(false), Some(13_000_000), Some(100_000), json!(["FHSA", "RRSP", "TFSA"])));
    let last = r["years"].as_array().unwrap().last().unwrap();
    assert_eq!((last["year"].as_i64(), last["kind"].as_str(), last["total"].as_i64(), r["timeline_years"].as_array().unwrap().len(), r["timeline"].as_array().unwrap().len()), (Some(this_year + 2), Some("projected"), Some(0), 3, 36));
    assert!(near(&last["plan_total"], 2_600_000), "26 paycheques of 1,000: {}", last["plan_total"]);
    let now = r["years"].as_array().unwrap().iter().find(|y| y["year"] == this_year).unwrap();
    assert!(near(&now["target_total"], 2_600_000) && now["due_total"].as_i64() <= now["target_total"].as_i64() && now["gap"].as_i64().unwrap() == now["total"].as_i64().unwrap() - now["due_total"].as_i64().unwrap(), "{now}");
    assert_eq!((r["plan_from"].as_i64(), r["years"][0]["target_total"].is_null(), r["totals"]["gap"].clone()), (Some(this_year), this_year > 2025, now["gap"].clone()));
    // A plan stretched back to 2025 and on by two more years: 2025's 20,000 falls 6,000 short of 26 paycheques, and later years are projected.
    let mut longer = r["scenario"].clone();
    (longer["first_year"], longer["last_year"]) = (json!(2025), json!(this_year + 4));
    let (_, l) = call(&app, Method::POST, "/api/room/try", &ada, Some(longer)).await;
    assert!(near(&l["years"][0]["gap"], -600_000) && near(&l["years"][0]["cum_target"], 2_600_000) && l["years"][0]["cum_total"] == 2_000_000, "{}", l["years"][0]);
    assert_eq!((l["plan_from"].as_i64(), l["until"].as_i64(), l["years"].as_array().unwrap().last().unwrap()["year"].as_i64()), (Some(2025), Some(this_year + 4), Some(this_year + 4)));
    // Value: real month ends, then one point a planned month, growing past what is put in.
    let v = &r["value"];
    let (n, actual) = (v["months"].as_array().unwrap().len(), v["actual"].as_u64().unwrap() as usize);
    assert!(actual >= 1 && n > actual && [&v["value"], &v["low"], &v["high"], &v["put_in"]].iter().all(|a| a.as_array().unwrap().len() == n));
    assert!(v["high"][n - 1].as_i64() > v["value"][n - 1].as_i64() && v["value"][n - 1].as_i64() > v["low"][n - 1].as_i64() && last["value"] == v["value"][n - 1]);

    // Try it with an employer who pays 10% of salary into the RRSP each January, before tax. Nothing is saved.
    let mut matched = base.clone();
    matched["deposits"].as_array_mut().unwrap().push(json!({"label": "Match", "payer": "employer", "amount": {"kind": "salary", "pct": "0.10"}, "when": {"kind": "yearly", "month": 1}, "into": "RRSP", "before_tax": true}));
    let (status, tried) = call(&app, Method::POST, "/api/room/try", &ada, Some(matched.clone())).await;
    assert_eq!(status, StatusCode::OK, "{tried}");
    let next = |r: &serde_json::Value, key: &str| r["timeline_years"][1][key].as_i64().unwrap();
    assert_eq!((tried["trying"].as_bool(), next(&tried, "rrsp_employer"), next(&tried, "before_tax"), next(&r, "rrsp_employer")), (Some(true), 1_300_000, 1_300_000, 0));
    // Claiming none of next year's RRSP deposits carries them forward and leaves tax to pay on the untaxed match.
    let mut held = matched.clone();
    held["claims"] = json!({ (this_year + 1).to_string(): { "rrsp_cents": 0 } });
    let (_, h) = call(&app, Method::POST, "/api/room/try", &ada, Some(held)).await;
    assert!(next(&h, "claim_rrsp") == 0 && next(&h, "carried_rrsp") > 0 && next(&h, "refund") < next(&tried, "refund") && next(&h, "rrsp_employer") == 1_300_000, "{}", h["timeline_years"][1]);
    let mut bad = base.clone();
    bad["order"] = json!(["FHSA", "FHSA"]);
    let (status, _) = call(&app, Method::POST, "/api/room/try", &ada, Some(bad.clone())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, r) = call(&app, Method::GET, "/api/room", &ada, None).await;
    assert_eq!((r["plans"].as_array().unwrap().len(), next(&r, "rrsp_employer")), (0, 0), "trying saves nothing");

    // Save both. The first saved plan becomes the user's own; the other is compared beside it and can be opened or promoted.
    let (status, _) = call(&app, Method::POST, "/api/room/plans", &ada, Some(json!({"name": "Broken", "plan": bad}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, one) = call(&app, Method::POST, "/api/room/plans", &ada, Some(json!({"name": "As it is", "plan": base}))).await;
    let (_, two) = call(&app, Method::POST, "/api/room/plans", &ada, Some(json!({"name": "With a match", "plan": matched}))).await;
    let (_, r) = call(&app, Method::GET, "/api/room", &ada, None).await;
    assert_eq!((r["plan_id"].clone(), r["plans"][0]["current"].as_bool(), r["plans"][1]["current"].as_bool(), next(&r, "rrsp_employer")), (one["id"].clone(), Some(true), Some(false), 0));
    assert!(r["plans"][1]["years"][1]["put_in"].as_i64().unwrap() == r["plans"][0]["years"][1]["put_in"].as_i64().unwrap() + 1_300_000);
    let (_, r) = call(&app, Method::GET, &format!("/api/room?plan={}", two["id"]), &ada, None).await;
    assert_eq!((r["plan_id"].clone(), next(&r, "rrsp_employer")), (two["id"].clone(), 1_300_000));
    let promote = json!({"name": "With a match", "plan": matched, "current": true});
    let (status, _) = call(&app, Method::PUT, &format!("/api/room/plans/{}", two["id"]), &bob, Some(promote.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another user cannot change it");
    let (status, _) = call(&app, Method::DELETE, &format!("/api/room/plans/{}", two["id"]), &bob, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = call(&app, Method::PUT, &format!("/api/room/plans/{}", two["id"]), &ada, Some(promote)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, r) = call(&app, Method::GET, "/api/room", &ada, None).await;
    assert_eq!((r["plan_id"].clone(), r["plans"][0]["current"].as_bool()), (two["id"].clone(), Some(false)));
    // Deleting the user's own plan falls back to the starting plan until another is promoted.
    let (status, _) = call(&app, Method::DELETE, &format!("/api/room/plans/{}", two["id"]), &ada, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, r) = call(&app, Method::GET, "/api/room", &ada, None).await;
    assert_eq!((r["plan_id"].is_null(), r["plans"].as_array().unwrap().len()), (true, 1));
    let (_, r) = call(&app, Method::GET, "/api/room", &bob, None).await;
    assert_eq!(r["configured"], false, "plans are per user");

    // FHSA deposits can be ticked as paid before tax too; that takes them out of the refund.
    let (_, r) = call(&app, Method::GET, "/api/room?year=2025", &ada, None).await;
    let (fhsa, refund) = (r["rrsp_deposits"].as_array().unwrap().iter().find(|d| d["account"] == "FHSA").unwrap()["id"].as_i64().unwrap(), r["claim"]["refund"].as_i64().unwrap());
    call(&app, Method::PUT, &format!("/api/transactions/{fhsa}/employer"), &ada, Some(json!({"employer": true}))).await;
    let (_, r) = call(&app, Method::GET, "/api/room?year=2025", &ada, None).await;
    assert!(r["claim"]["refund"].as_i64().unwrap() < refund && r["summary"]["fhsa_yearly"]["used"] == 800_000, "no refund on it, room still used");

    // A deposit from before the starting year still shows: its year is listed and can be opened, with deposits only.
    let (_, tfsa) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "TFSA", "kind": "TFSA"}))).await;
    call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": tfsa["id"], "date": "2022-06-01", "kind": "DEPOSIT", "amount": "3000"}))).await;
    let (_, r) = call(&app, Method::GET, "/api/room?year=2022", &ada, None).await;
    assert_eq!((r["year"].as_i64(), r["tracked"].as_bool(), r["months"][5]["tfsa"].as_i64(), r["claim"].is_null()), (Some(2022), Some(false), Some(300_000), true));
    assert_eq!((r["years"][0]["year"].as_i64(), r["years"][0]["tfsa"].as_i64(), r["years"][0]["refund"].is_null(), r["years"][3]["refund"].is_null()), (Some(2022), Some(300_000), true, false));
}

#[sqlx::test(migrations = "../../migrations")]
async fn dated_room_forecast_uses_saved_targets_and_preserves_the_ledger(db: PgPool) {
    use chrono::Datelike;
    let app = test_app(db.clone());
    let (_, account) = user(&db,"calendar-fixture").await;
    let year = chrono::Utc::now().year();
    let future = year + 1;
    let settings = json!({"base_year":year-2,"tfsa":"16000","fhsa_yearly":"8000","fhsa_lifetime":"40000","rrsp":"32000","gross_income":"90000","marginal_tax_rate":"0.32","province":"ON","employer_dcpp":"2000"});
    call(&app, Method::PUT,"/api/room/settings",&account,Some(settings)).await;
    for (kind, amounts) in [("RRSP",[600,2200,3000,3400]),("TFSA",[700,1200,1600,800]),("FHSA",[0,3000,4000,4200])] {
        let (_,a) = call(&app,Method::POST,"/api/accounts",&account,Some(json!({"kind":kind,"name":kind}))).await;
        for (i,amount) in amounts.into_iter().enumerate().filter(|(_,v)|*v>0) {
            for month in [1,2] {
                call(&app,Method::POST,"/api/transactions",&account,Some(json!({"account_id":a["id"],"kind":"DEPOSIT","date":format!("{}-{month:02}-01",year-3+i as i32),"amount":(amount/2).to_string()}))).await;
            }
        }
    }
    let mut plan = json!({"first_year":year-1,"last_year":future+1,"order":["FHSA","RRSP","TFSA"],"growth":"0.04",
        "jobs":[{"name":"Salary","salary_cents":9_000_000,"pay_periods":26,"pension_cents":200_000}],
        "deposits":[{"label":"Savings","payer":"me","amount":{"kind":"fixed","cents":45_000},"when":{"kind":"paycheque"}}]});
    for y in [year,future] {
        plan["calendars"][y.to_string()] = json!({"first_pay":format!("{y}-01-12"),"frequency":"biweekly","per_pay":45_000,
            "policy":"baseline","refund_date":format!("{y}-04-15"),"refund_cents":245_000,"refund_percent":100,"relief_percent":100,"net_per_pay":240_000,"authorization":"draft"});
    }
    let url = format!("/api/room?year={future}");
    let (_,prev) = call(&app,Method::POST,&format!("/api/room/try?year={future}"),&account,Some(plan.clone())).await;
    assert_eq!(prev["trying"],true);
    assert_eq!(prev["comparisons"].as_array().unwrap().len(),3);
    assert!(prev["calendar"]["events"].as_array().unwrap().len() >= 27);
    let (status,body) = call(&app,Method::POST,"/api/room/plans",&account,Some(json!({"name":"Annual savings","plan":plan}))).await;
    assert_eq!(status,StatusCode::OK,"{body}");
    let root = format!("/api/room/plans/{}/revisions",body["id"]);
    let (_,versions) = call(&app,Method::GET,&root,&account,None).await;
    let (_,history) = call(&app,Method::GET,&format!("{root}/{}",versions[0][0]),&account,None).await;
    assert_eq!(history["calendars"][future.to_string()]["per_pay"],45_000);
    let (_,saved) = call(&app,Method::GET,&url,&account,None).await;
    let target = |r: &serde_json::Value| r["years"].as_array().unwrap().iter().find(|x|x["year"] == future).unwrap()["target_total"].as_i64().unwrap();
    assert_eq!(target(&saved),target(&prev));
    let progress = saved["progress"].as_array().unwrap();
    for event in progress {
        for (parts, amount) in [("scheduled", "target"), ("recorded", "actual")] {
            let split = event[parts].as_array().unwrap();
            assert_eq!(split.len(), 5);
            assert_eq!(split.iter().map(|n| n.as_i64().unwrap()).sum::<i64>(), event[amount].as_i64().unwrap());
        }
    }
    assert!(progress.windows(2).all(|p| p[0]["date"].as_str() < p[1]["date"].as_str()));
    assert_eq!(progress.last().unwrap()["planned"].as_i64().unwrap(), target(&saved));
    assert_eq!(saved["years"][0]["year"],year-3);
    assert!(saved["years"][0]["target"].is_null());
    plan["calendars"][future.to_string()]["per_pay"] = json!(90_000);
    let (_,edited) = call(&app,Method::POST,&format!("/api/room/try?year={future}"),&account,Some(plan)).await;
    assert!(target(&edited)>target(&saved));
    let (_,adopted) = call(&app,Method::GET,&url,&account,None).await;
    assert_eq!(target(&adopted),target(&saved));
    if let Ok(path) = std::env::var("ROOM_PREVIEW_DIR") {
        let path = std::path::Path::new(&path);
        std::fs::create_dir_all(path).unwrap();
        for y in year-3..=future+1 {
            let (_,r) = call(&app,Method::GET,&format!("/api/room?year={y}"),&account,None).await;
            std::fs::write(path.join(format!("{y}.json")),serde_json::to_vec(&r).unwrap()).unwrap();
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn fhsa_stops_allocating_after_the_final_participation_year(db: PgPool) {
    let app=test_app(db.clone());
    let (_,cookie)=user(&db,"ada").await;
    let mut settings=json!({"base_year":2023,"fhsa_since":2023,"tfsa":"0","fhsa_yearly":"8000","fhsa_lifetime":"40000","rrsp":"0","gross_income":"80000","marginal_tax_rate":"0.3","employer_dcpp":"0"});
    for (last, year) in [(None,2039),(Some(2030),2031)] {
        settings["fhsa_last_year"]=json!(last);
        assert_eq!(call(&app,Method::PUT,"/api/room/settings",&cookie,Some(settings.clone())).await.0,StatusCode::NO_CONTENT);
        let (_,r)=call(&app,Method::GET,"/api/room",&cookie,None).await;
        let mut scenario=r["scenario"].clone(); scenario["last_year"]=json!(2039);
        scenario["deposits"]=json!([{"label":"Savings","payer":"me","from":format!("{year}-01"),"amount":{"kind":"fixed","cents":10000},"when":{"kind":"paycheque"}}]);
        let (_,r)=call(&app,Method::POST,&format!("/api/room/try?year={year}"),&cookie,Some(scenario)).await;
        assert_eq!(r["summary"]["assumptions"]["fhsa_open"],false,"{r}");
        assert_eq!(r["summary"]["fhsa_lifetime"]["remaining"],0);
        assert_eq!(r["years"].as_array().unwrap().iter().find(|v|v["year"]==year).unwrap()["plan"]["fhsa"],0);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn cutoff_indexing_closed_years_and_strategy_comparison(db: PgPool) {
    let app = test_app(db.clone());
    let (_, cookie) = user(&db, "ada").await;
    let settings = json!({"base_year":2026,"tfsa":"20000","fhsa_yearly":"8000","fhsa_lifetime":"40000","rrsp":"40000","gross_income":"150000","marginal_tax_rate":"0.43","province":"ON","employer_dcpp":"0"});
    assert_eq!(call(&app, Method::PUT, "/api/room/settings", &cookie, Some(settings)).await.0, StatusCode::NO_CONTENT);
    let (_, a) = call(&app, Method::POST, "/api/accounts", &cookie, Some(json!({"kind":"RRSP","name":"RRSP"}))).await;
    call(&app, Method::POST, "/api/transactions", &cookie, Some(json!({"account_id":a["id"],"date":"2027-03-01","kind":"DEPOSIT","amount":"2000"}))).await;
    call(&app, Method::POST, "/api/transactions", &cookie, Some(json!({"account_id":a["id"],"date":"2027-08-01","kind":"DEPOSIT","amount":"3000"}))).await;

    let plan = json!({
        "first_year": 2027, "last_year": 2029, "order": ["FHSA","RRSP","TFSA"], "growth": "0.05", "tax_index_pct": "2",
        "jobs": [{"name":"Work","salary_cents":15_000_000,"pay_periods":26,"pension_cents":0}],
        "deposits": [{"label":"Match","payer":"employer","amount":{"kind":"salary","pct":"0.05"},"when":{"kind":"yearly","month":1},"into":"RRSP","before_tax":true}],
        "calendars": {"2027": {"first_pay":"2027-01-12","frequency":"biweekly","per_pay":100_000,"policy":"baseline","refund_percent":100,"relief_percent":100,"net_per_pay":350_000,"authorization":"draft"}},
        "closed_years": {"2027": {"rrsp_ded_cents": 200_000, "fhsa_ded_cents": null}},
        "room_overrides": {"2028": {"rrsp_cents": 6_000_000}}
    });
    let (_, mid) = call(&app, Method::POST, "/api/room/try?year=2027&as_of=2027-06-01", &cookie, Some(plan.clone())).await;
    assert_eq!(mid["as_of"], "2027-06-01");
    assert_eq!(mid["strategy_comparisons"].as_array().unwrap().len(), 2);
    // Only the March deposit is <= 2027-06-01; August deposit is excluded by cutoff, and closed_years suppresses forecast months.
    assert_eq!(mid["summary"]["rrsp"]["used"], 200_000);
    assert_eq!(mid["claim"]["claim_rrsp"], 200_000);
    let (_, y2028) = call(&app, Method::POST, "/api/room/try?year=2028", &cookie, Some(plan)).await;
    assert_eq!(y2028["tax"]["ontario_index_pct"], "2");
    assert_eq!(y2028["years"].as_array().unwrap().iter().find(|v| v["year"] == 2028).unwrap()["left"].is_object(), true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn annual_schedule_is_private_and_preserves_receipts(db: PgPool) {
    let app = test_app(db.clone());
    let (_, owner) = user(&db,"ada").await;
    let (_, other) = user(&db,"bob").await;
    let year = chrono::Datelike::year(&stash_server::today(&db).await.unwrap());
    let settings = json!({"base_year":year,"tfsa":"7000","fhsa_yearly":"8000","fhsa_lifetime":"40000","rrsp":"10000","gross_income":"80000","marginal_tax_rate":"0.3","plan_per_pay":"100","employer_dcpp":"0"});
    for who in [&owner,&other] {
        assert_eq!(call(&app,Method::PUT,"/api/room/settings",who,Some(settings.clone())).await.0, StatusCode::NO_CONTENT);
    }
    let body = json!({"settings":{"first":format!("{year}-01-08"), "order":[0,1,2], "method":"proportional","cents":[10000,30000,20000]}});
    let url = "/api/room/schedule";
    let read = "/api/room?tracking=true";
    let (status,pays) = call(&app,Method::POST,url,&owner,Some(body.clone())).await;
    assert_eq!(status,StatusCode::OK);
    assert_eq!(pays.as_array().unwrap().len(),26);
    assert_eq!(call(&app,Method::GET,read,&owner,None).await.1["schedules"],json!([]));
    assert_eq!(call(&app,Method::PUT,url,&owner,Some(body.clone())).await.0,StatusCode::OK);
    assert_eq!(call(&app,Method::PUT,url,&owner,Some(body)).await.0,StatusCode::UNPROCESSABLE_ENTITY);
    let (_,result) = call(&app,Method::GET,read,&owner,None).await;
    assert_eq!(result["years"][0]["target_total"],60000);
    assert_eq!(result["years"][0]["total"],0);
    let annual = json!({"settings":{"year":year-1,"cents":[500,0,12000]}});
    assert_eq!(call(&app,Method::PUT,url,&owner,Some(annual.clone())).await.0, StatusCode::OK);
    assert!(call(&app,Method::PUT,url,&owner,Some(annual)).await.0.is_client_error());
    let (_,past)=call(&app,Method::GET,&format!("{read}&year={}",year-1),&owner,None).await;
    assert_eq!(past["years"][0]["target_total"],12500);
    assert_eq!(past["years"][0]["gap"],-12500);
    assert_eq!(past["schedules"][0]["pays"],json!([]));
    assert_eq!(past["progress"],json!([]));
    let revision=&result["schedules"][0]["id"];
    let annual=json!({"revision":revision,"settings":{"year":year,"cents":[1000,2000,3000]}});
    assert_eq!(call(&app,Method::PUT,url,&owner,Some(annual)).await.0,StatusCode::OK);
    let (_,now)=call(&app,Method::GET,read,&owner,None).await;
    assert_eq!(now["years"][1]["target_total"],6000);
    assert_eq!(now["progress"],json!([]));
    assert_eq!(now["schedules"][1]["id"],*revision);
    assert_eq!(call(&app,Method::GET,read,&other,None).await.1["schedules"],json!([]));
}
