//! Net-worth extras (balances outside the ledger), savings goals and the one-button export.

use axum::extract::{Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use stash_core::returns::months_to_reach;
use stash_core::Money;

use crate::auth::AuthUser;
use crate::xlsx::{build_workbook, csv_cell, Cell, Sheet};
use crate::{Api, ApiError, AppState};

#[derive(Serialize, sqlx::FromRow)]
pub struct Balance {
    id: i64,
    name: String,
    kind: String,
    amount_cents: i64,
    updated_on: NaiveDate,
}

pub async fn balances(State(st): State<AppState>, user: AuthUser) -> Api<Json<Vec<Balance>>> {
    Ok(Json(sqlx::query_as("SELECT id, name, kind, amount_cents, updated_on FROM balances WHERE user_id = $1 ORDER BY kind, name").bind(user.id).fetch_all(&st.db).await?))
}

#[derive(Deserialize)]
pub struct NewBalance {
    name: String,
    kind: String,
    amount: Decimal,
}

/// Creates a balance, or updates the one with the same name.
pub async fn put_balance(State(st): State<AppState>, user: AuthUser, Json(b): Json<NewBalance>) -> Api<StatusCode> {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 60 || !matches!(b.kind.as_str(), "ASSET" | "DEBT") {
        return Err(ApiError::invalid("Give it a name of up to 60 characters."));
    }
    if b.amount.is_sign_negative() || b.amount > Decimal::from(1_000_000_000) {
        return Err(ApiError::invalid("Enter the amount as a positive number. Pick \"I owe\" for debts."));
    }
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(user.id).fetch_one(&mut *tx).await?;
    let saved = sqlx::query("INSERT INTO balances (user_id, name, kind, amount_cents, updated_on) VALUES ($1, $2, $3, $4, (now() AT TIME ZONE 'America/Toronto')::date) ON CONFLICT (user_id, name) DO UPDATE SET revision=balances.revision+1, kind = $3, amount_cents = $4, updated_on = (now() AT TIME ZONE 'America/Toronto')::date WHERE balances.terms IS NULL AND balances.asset_type IS NULL")
        .bind(user.id)
        .bind(name)
        .bind(&b.kind)
        .bind(Money::from_dollars(b.amount).cents())
        .execute(&mut *tx)
        .await?;
    if saved.rows_affected() == 0 { return Err(ApiError::invalid("Edit this balance in Debts.")); }
    record_net(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Notes today's net of all balances, so the net-worth chart shows the change from today on.
pub(crate) async fn record_net(tx: &mut sqlx::PgConnection, user_id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO balance_history (user_id, date, net_cents) \
         SELECT $1, (now() AT TIME ZONE 'America/Toronto')::date, COALESCE(sum(CASE kind WHEN 'ASSET' THEN amount_cents ELSE -amount_cents END), 0)::bigint FROM balances WHERE user_id = $1 \
         ON CONFLICT (user_id, date) DO UPDATE SET net_cents = EXCLUDED.net_cents",
    )
    .bind(user_id)
    .execute(tx)
    .await?;
    Ok(())
}

pub async fn delete_balance(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(user.id).fetch_one(&mut *tx).await?;
    let n = sqlx::query("DELETE FROM balances WHERE id = $1 AND user_id = $2 AND NOT EXISTS (SELECT 1 FROM debt_activity WHERE user_id=$2 AND (balance_id=$1 OR cash_id=$1))").bind(id).bind(user.id).execute(&mut *tx).await?.rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    record_net(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(sqlx::FromRow)]
struct GoalRow {
    id: i64,
    name: String,
    target_cents: i64,
    account_ids: Vec<i64>,
    balance_ids: Vec<i64>,
}

/// Each goal with what is saved toward it, the recent monthly pace, and the month it is reached at that pace.
pub async fn goals(State(st): State<AppState>, user: AuthUser) -> Api<Json<Vec<Value>>> {
    let rows: Vec<GoalRow> = sqlx::query_as("SELECT id, name, target_cents, account_ids, balance_ids FROM goals WHERE user_id = $1 ORDER BY id").bind(user.id).fetch_all(&st.db).await?;
    if rows.is_empty() {
        return Ok(Json(vec![]));
    }
    let valued = crate::ledger::valued(&st.db, user.id).await?;
    let assets: Vec<(i64, i64)> = sqlx::query_as("SELECT id, amount_cents FROM balances WHERE user_id = $1 AND kind = 'ASSET'").bind(user.id).fetch_all(&st.db).await?;
    // shortcut: USD deposits are counted at par, convert with the day's rate if a goal is ever tied to a USD-funded account.
    let flows: Vec<(i64, i64)> = sqlx::query_as("SELECT account_id, sum(amount_cents)::bigint FROM transactions WHERE user_id = $1 AND kind IN ('DEPOSIT', 'WITHDRAWAL') AND date <= (now() AT TIME ZONE 'America/Toronto')::date AND date > (now() AT TIME ZONE 'America/Toronto')::date - 183 GROUP BY account_id").bind(user.id).fetch_all(&st.db).await?;
    let today = crate::today(&st.db).await?;

    Ok(Json(
        rows.into_iter()
            .map(|g| {
                let saved = valued.values.iter().filter(|v| g.account_ids.contains(&v.account)).map(|v| v.total).sum::<Money>()
                    + Money::from_cents(assets.iter().filter(|(id, _)| g.balance_ids.contains(id)).map(|(_, c)| c).sum());
                let monthly = Money::from_cents(flows.iter().filter(|(id, _)| g.account_ids.contains(id)).map(|(_, c)| c).sum::<i64>() / 6);
                let target = Money::from_cents(g.target_cents);
                let reach = months_to_reach(saved, target, monthly).map(|m| (today + Months::new(m)).format("%Y-%m").to_string());
                json!({ "id": g.id, "name": g.name, "target_cents": target, "saved_cents": saved, "monthly_cents": monthly, "reach": reach, "account_ids": g.account_ids, "balance_ids": g.balance_ids })
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct NewGoal {
    name: String,
    target: Decimal,
    #[serde(default)]
    account_ids: Vec<i64>,
    #[serde(default)]
    balance_ids: Vec<i64>,
}

/// Creates a goal, or updates the one with the same name.
pub async fn put_goal(State(st): State<AppState>, user: AuthUser, Json(g): Json<NewGoal>) -> Api<StatusCode> {
    let name = g.name.trim();
    if name.is_empty() || name.chars().count() > 60 || g.target <= Decimal::ZERO || g.target > Decimal::from(1_000_000_000) {
        return Err(ApiError::invalid("Give the goal a name and a target amount above zero."));
    }
    if g.account_ids.is_empty() && g.balance_ids.is_empty() {
        return Err(ApiError::invalid("Pick at least one account or balance that counts toward the goal."));
    }
    let (owned,): (i64,) = sqlx::query_as("SELECT (SELECT count(*) FROM accounts WHERE user_id = $1 AND id = ANY($2)) + (SELECT count(*) FROM balances WHERE user_id = $1 AND id = ANY($3))")
        .bind(user.id)
        .bind(&g.account_ids)
        .bind(&g.balance_ids)
        .fetch_one(&st.db)
        .await?;
    let distinct = |ids: &[i64]| ids.iter().collect::<std::collections::HashSet<_>>().len() as i64;
    if owned != distinct(&g.account_ids) + distinct(&g.balance_ids) {
        return Err(ApiError::not_found());
    }
    sqlx::query("INSERT INTO goals (user_id, name, target_cents, account_ids, balance_ids) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (user_id, name) DO UPDATE SET target_cents = $3, account_ids = $4, balance_ids = $5")
        .bind(user.id)
        .bind(name)
        .bind(Money::from_dollars(g.target).cents())
        .bind(&g.account_ids)
        .bind(&g.balance_ids)
        .execute(&st.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_goal(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    let n = sqlx::query("DELETE FROM goals WHERE id = $1 AND user_id = $2").bind(id).bind(user.id).execute(&st.db).await?.rows_affected();
    if n == 0 { Err(ApiError::not_found()) } else { Ok(StatusCode::NO_CONTENT) }
}

/// Everything the user has entered or imported, as one JSON file. The brokerage token is never included.
pub async fn export(State(st): State<AppState>, user: AuthUser) -> Api<impl IntoResponse> {
    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let mut parts = vec![];
    for (key,table,order) in [
        ("accounts","accounts","id"), ("transactions","transactions","date,id"),
        ("room_settings","room_settings","user_id"), ("room_overrides","room_overrides","year"),
        ("room_plans","room_plans","id"), ("room_plan_revisions","room_plan_revisions","id"),
        ("saving_schedules","saving_schedules","year,id"),
        ("budget_months","budget_months","category_id,effective"),
        ("category_groups","category_groups","id"), ("categories","categories","id"), ("category_rules","category_rules","id"),
        ("spend_payroll","spend_payroll","user_id"), ("spend_extra_income","spend_extra_income","date,id"),
        ("spending","spend_txns","date,id"),
        ("debt_activity","debt_activity","id"), ("balances","balances","id"), ("balance_history","balance_history","date"), ("goals","goals","id")
    ] {
        let sql = format!("SELECT COALESCE(jsonb_agg(to_jsonb(t)-'user_id' ORDER BY {order}), '[]')::text FROM {table} t WHERE user_id=$1");
        let rows: String = sqlx::query_scalar(&sql).bind(user.id).fetch_one(&mut *tx).await?;
        parts.push(format!("\"{key}\":{rows}"));
    }
    tx.commit().await?;
    Ok(([(CONTENT_TYPE, "application/json"), (CONTENT_DISPOSITION, "attachment; filename=\"maple-stash-export.json\"")], format!("{{{}}}", parts.join(","))))
}

type SpendExportRow = (NaiveDate, String, String, String, String, i64, Option<String>, Option<String>);
type BudgetExportRow = (Option<String>, String, String, String, Option<i64>);
type InvestExportRow = (NaiveDate, String, String, String, Option<String>, Option<Decimal>, i64, String, bool);
type BalanceExportRow = (String, String, i64, NaiveDate);

async fn load_export_rows(
    db: &sqlx::PgPool,
    user_id: i64,
) -> Api<(Vec<SpendExportRow>, Vec<BudgetExportRow>, Vec<InvestExportRow>, Vec<BalanceExportRow>)> {
    let spend: Vec<SpendExportRow> = sqlx::query_as(
        "SELECT s.date, s.source, s.description, s.detail, s.txn_type, s.amount_cents, c.name, g.name \
         FROM spend_txns s \
         LEFT JOIN categories c ON c.id = s.category_id \
         LEFT JOIN category_groups g ON g.id = c.group_id \
         WHERE s.user_id = $1 ORDER BY s.date DESC, s.id DESC",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;

    let budgets: Vec<BudgetExportRow> = sqlx::query_as(
        "SELECT g.name, c.kind, c.name, COALESCE(m.basis,c.basis), CASE WHEN m.effective IS NULL THEN c.budget_cents ELSE m.budget_cents END \
         FROM categories c \
         LEFT JOIN LATERAL (SELECT * FROM budget_months WHERE user_id=$1 AND category_id=c.id AND effective <= (now() AT TIME ZONE 'America/Toronto')::date ORDER BY effective DESC LIMIT 1) m ON true
         LEFT JOIN category_groups g ON g.id = c.group_id \
         WHERE c.user_id = $1 AND c.kind IN ('EXPENSE', 'ALLOCATION') \
         ORDER BY COALESCE(g.sort_order, 99), c.sort_order, c.name",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;

    let invest: Vec<InvestExportRow> = sqlx::query_as(
        "SELECT t.date, a.name, a.kind, t.kind, t.symbol, t.units, t.amount_cents, t.currency, t.employer \
         FROM transactions t JOIN accounts a ON a.id = t.account_id \
         WHERE t.user_id = $1 ORDER BY t.date DESC, t.id DESC",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;

    let balances: Vec<BalanceExportRow> = sqlx::query_as(
        "SELECT name, kind, amount_cents, updated_on FROM balances WHERE user_id = $1 ORDER BY kind, name",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;

    Ok((spend, budgets, invest, balances))
}

/// Combined Spending + Investment CSV export (available in Demo and signed-in accounts).
pub async fn export_csv(State(st): State<AppState>, user: AuthUser) -> Api<impl IntoResponse> {
    let (spend, _, invest, balances) = load_export_rows(&st.db, user.id).await?;
    let mut lines = vec!["Section,Date,Account or Source,Description or Symbol,Type or Action,Category or Account Kind,Units,Amount,Currency,Detail".to_owned()];
    for (date, src, desc, detail, ttype, cents, cat, grp) in spend {
        let cat_label = match (grp, cat) {
            (Some(g), Some(c)) => format!("{g} / {c}"),
            (_, Some(c)) => c,
            _ => "Unlabelled".into(),
        };
        lines.push(
            [
                csv_cell("Spending"),
                date.to_string(),
                csv_cell(&src),
                csv_cell(&desc),
                csv_cell(&ttype),
                csv_cell(&cat_label),
                "".into(),
                Money::from_cents(cents).to_string(),
                "CAD".into(),
                csv_cell(&detail),
            ]
            .join(","),
        );
    }
    for (date, acct, akind, tkind, sym, units, cents, curr, emp) in invest {
        lines.push(
            [
                csv_cell("Investment"),
                date.to_string(),
                csv_cell(&acct),
                csv_cell(sym.as_deref().unwrap_or("")),
                csv_cell(&tkind),
                csv_cell(&akind),
                units.map(|u| u.normalize().to_string()).unwrap_or_default(),
                Money::from_cents(cents).to_string(),
                csv_cell(&curr),
                if emp { csv_cell("Employer") } else { "".into() },
            ]
            .join(","),
        );
    }
    for (name, kind, cents, updated_on) in balances {
        lines.push(
            [
                csv_cell("Balance"),
                updated_on.to_string(),
                csv_cell(&name),
                "".into(),
                csv_cell(&kind),
                "".into(),
                "".into(),
                Money::from_cents(cents).to_string(),
                "CAD".into(),
                "".into(),
            ]
            .join(","),
        );
    }
    Ok((
        [(CONTENT_TYPE, "text/csv;charset=utf-8"), (CONTENT_DISPOSITION, "attachment; filename=\"maple-stash-export.csv\"")],
        lines.join("\r\n"),
    ))
}

/// Multi-sheet Excel (.xlsx) workbook export of Spending, Budgets, Investments, and Balances.
pub async fn export_xlsx(State(st): State<AppState>, user: AuthUser) -> Api<impl IntoResponse> {
    let (spend, budgets, invest, balances) = load_export_rows(&st.db, user.id).await?;

    let mut spend_rows = vec![vec![
        Cell::Text("Date".into()),
        Cell::Text("Source".into()),
        Cell::Text("Description".into()),
        Cell::Text("Detail".into()),
        Cell::Text("Type".into()),
        Cell::Text("Amount CAD".into()),
        Cell::Text("Category".into()),
        Cell::Text("Group".into()),
    ]];
    for (date, src, desc, detail, ttype, cents, cat, grp) in spend {
        spend_rows.push(vec![
            Cell::Text(date.to_string()),
            Cell::Text(src),
            Cell::Text(desc),
            Cell::Text(detail),
            Cell::Text(ttype),
            Cell::cents(cents),
            Cell::Text(cat.unwrap_or_else(|| "Unlabelled".into())),
            Cell::Text(grp.unwrap_or_default()),
        ]);
    }

    let mut budget_rows = vec![vec![
        Cell::Text("Group".into()),
        Cell::Text("Type".into()),
        Cell::Text("Category".into()),
        Cell::Text("Basis".into()),
        Cell::Text("Budget CAD".into()),
    ]];
    for (grp, kind, name, basis, budget_cents) in budgets {
        budget_rows.push(vec![
            Cell::Text(grp.unwrap_or_default()),
            Cell::Text(kind),
            Cell::Text(name),
            Cell::Text(basis),
            budget_cents.map(Cell::cents).unwrap_or(Cell::Blank),
        ]);
    }

    let mut invest_rows = vec![vec![
        Cell::Text("Date".into()),
        Cell::Text("Account".into()),
        Cell::Text("Account Kind".into()),
        Cell::Text("Action".into()),
        Cell::Text("Symbol".into()),
        Cell::Text("Units".into()),
        Cell::Text("Amount".into()),
        Cell::Text("Currency".into()),
        Cell::Text("Employer".into()),
    ]];
    for (date, acct, akind, tkind, sym, units, cents, curr, emp) in invest {
        let units_cell = units.and_then(|u| u.to_string().parse::<f64>().ok()).map(Cell::Number).unwrap_or(Cell::Blank);
        invest_rows.push(vec![
            Cell::Text(date.to_string()),
            Cell::Text(acct),
            Cell::Text(akind),
            Cell::Text(tkind),
            Cell::Text(sym.unwrap_or_default()),
            units_cell,
            Cell::cents(cents),
            Cell::Text(curr),
            Cell::Text(if emp { "Yes" } else { "No" }.into()),
        ]);
    }

    let mut balance_rows = vec![vec![
        Cell::Text("Name".into()),
        Cell::Text("Kind".into()),
        Cell::Text("Balance CAD".into()),
        Cell::Text("Updated On".into()),
    ]];
    for (name, kind, cents, updated_on) in balances {
        balance_rows.push(vec![
            Cell::Text(name),
            Cell::Text(kind),
            Cell::cents(cents),
            Cell::Text(updated_on.to_string()),
        ]);
    }

    let bytes = build_workbook(&[
        Sheet { name: "Spending".into(), rows: spend_rows },
        Sheet { name: "Budgets".into(), rows: budget_rows },
        Sheet { name: "Investments".into(), rows: invest_rows },
        Sheet { name: "Net Worth".into(), rows: balance_rows },
    ])
    .map_err(ApiError::invalid)?;
    Ok((
        [
            (CONTENT_TYPE, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            (CONTENT_DISPOSITION, "attachment; filename=\"maple-stash-export.xlsx\""),
        ],
        bytes,
    ))
}
