use axum::{extract::{Path, Query, State}, http::StatusCode, Json};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as DbJson;
use stash_core::debt::{valid_rate, Statement, Terms, LIMIT};

use crate::{auth::AuthUser, home::record_net, today, Api, ApiError, AppState};

#[derive(sqlx::FromRow, Serialize)]
struct Account {
    id: i64,
    name: String,
    kind: String,
    asset_type: Option<String>,
    amount_cents: i64,
    updated_on: NaiveDate,
    opened: Option<NaiveDate>,
    terms: Option<DbJson<Terms>>,
    version: i64,
}

const ACCOUNTS: &str = "SELECT id,name,kind,asset_type,amount_cents,updated_on,opened,terms,revision AS version
    FROM balances WHERE user_id=$1";

pub async fn book(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let accounts: Vec<Account> = sqlx::query_as(&format!("{ACCOUNTS} ORDER BY name"))
        .bind(user.id).fetch_all(&mut *tx).await?;
    // Matches undo: an entry can be reversed only while both balances are as it left them.
    let entries: String = sqlx::query_scalar("SELECT COALESCE(jsonb_agg((to_jsonb(a)-'user_id')
            || jsonb_build_object('undoable',COALESCE(b.revision=a.debt_revision AND c.revision=a.cash_revision,false))
            ORDER BY a.posted DESC,a.id DESC),'[]')::text
        FROM debt_activity a LEFT JOIN balances b ON b.id=a.balance_id AND b.user_id=a.user_id
        LEFT JOIN balances c ON c.id=a.cash_id AND c.user_id=a.user_id WHERE a.user_id=$1").bind(user.id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let activity: Value = serde_json::from_str(&entries).map_err(|_| ApiError::invalid("Cannot read activity."))?;
    Ok(Json(json!({"accounts":accounts,"activity":activity,"today":today(&st.db).await?})))
}

#[derive(Deserialize)]
pub struct Scenario {
    payment: Option<i64>,
    extra: Option<i64>,
    renewal: Option<f64>,
    posted: Option<NaiveDate>,
}

pub async fn forecast(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Query(s): Query<Scenario>) -> Api<Json<Value>> {
    let a: Account = sqlx::query_as(&format!("{ACCOUNTS} AND id=$2"))
        .bind(user.id).bind(id).fetch_optional(&st.db).await?.ok_or_else(ApiError::not_found)?;
    let t = a.terms.ok_or_else(|| ApiError::invalid("Add loan terms first."))?;
    let payment = s.payment.unwrap_or(t.payment);
    let extra = s.extra.unwrap_or(0);
    if !(0..=LIMIT).contains(&payment) || !(0..=LIMIT).contains(&extra) || !valid_rate(s.renewal) {
        return Err(ApiError::invalid("Check the proposed payment or rate."));
    }
    if let Some(day) = s.posted {
        if day < a.updated_on || day.year() > 2200 { return Err(ApiError::invalid("Check the posting date.")); }
        return Ok(Json(json!({"interest":t.rate.map(|r| t.interest(a.amount_cents,a.updated_on,day,r))})));
    }
    let base = t.forecast(a.amount_cents, a.updated_on, payment, None);
    let plan = t.forecast(a.amount_cents, a.updated_on, payment + extra, s.renewal);
    Ok(Json(json!({"base":base,"plan":plan})))
}

#[derive(Deserialize)]
pub struct Edit {
    id: Option<i64>,
    version: Option<i64>,
    name: String,
    amount_cents: i64,
    updated_on: NaiveDate,
    asset_type: Option<String>,
    terms: Option<Terms>,
}

async fn lock(db: &mut sqlx::PgConnection, uid: i64) -> Api<()> {
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(uid).fetch_one(db).await?;
    Ok(())
}

fn stale() -> ApiError {
    ApiError(StatusCode::CONFLICT, "Balances changed. Reload before saving.".into())
}

async fn current(db: &mut sqlx::PgConnection, uid: i64, id: i64, version: Option<i64>) -> Api<Account> {
    let a: Account = sqlx::query_as(&format!("{ACCOUNTS} AND id=$2"))
        .bind(uid).bind(id).fetch_optional(db).await?.ok_or_else(ApiError::not_found)?;
    if Some(a.version) != version { return Err(stale()); }
    Ok(a)
}

pub async fn save(State(st): State<AppState>, user: AuthUser, Json(mut e): Json<Edit>) -> Api<Json<i64>> {
    let name = e.name.trim();
    let day = today(&st.db).await?;
    if name.is_empty() || name.chars().count() > 60 || !(0..=LIMIT).contains(&e.amount_cents)
        || e.updated_on > day || e.updated_on.year() < 1900 {
        return Err(ApiError::invalid("Check the name, balance and as-of date."));
    }
    let mut converted = None;
    if let Some(t) = &mut e.terms {
        if t.comments.chars().count() > 4000 || t.comments.contains('\0') {
            return Err(ApiError::invalid("Use up to 4,000 characters for comments."));
        }
        if let Some(fx) = &t.fx {
            if fx.quoted > day || fx.quoted.year() < 1900 || fx.initial.is_some_and(|n| n < fx.balance) {
                return Err(ApiError::invalid("Check the exchange date and original amount."));
            }
            t.initial = fx.initial.map(|n| fx.cad(n)).transpose().map_err(ApiError::invalid)?;
            t.payment = fx.cad(fx.payment).map_err(ApiError::invalid)?;
            converted = Some(fx.cad(fx.balance).map_err(ApiError::invalid)?);
        }
    }
    let kind = match (&e.terms, e.asset_type.as_deref()) {
        (Some(t), None) => {
            t.validate(e.amount_cents, e.updated_on).map_err(ApiError::invalid)?;
            "DEBT"
        }
        (None, Some("Cash" | "Property" | "Other")) => "ASSET",
        _ => return Err(ApiError::invalid("Choose a debt or asset type.")),
    };
    let mut terms = e.terms;
    let mut tx = st.db.begin().await?;
    lock(&mut tx,user.id).await?;
    let duplicate: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM balances WHERE user_id=$1 AND lower(name)=lower($2) AND id IS DISTINCT FROM $3)")
        .bind(user.id).bind(name).bind(e.id).fetch_one(&mut *tx).await?;
    if duplicate { return Err(ApiError::invalid("That balance name is already in use.")); }
    let history: bool = if let Some(id) = e.id {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM debt_activity WHERE user_id=$1 AND balance_id=$2)")
            .bind(user.id).bind(id).fetch_one(&mut *tx).await?
    } else { false };
    if !history && converted.is_some_and(|cad| cad != e.amount_cents) {
        return Err(ApiError::invalid("Check the CAD conversion."));
    }
    let id: i64 = if let Some(id) = e.id {
        let old = current(&mut tx,user.id,id,e.version).await?;
        if old.kind != kind { return Err(ApiError::invalid("Cannot switch between assets and debts.")); }
        let fx = terms.as_ref().and_then(|t| t.fx.as_ref());
        if history {
            let previous = old.terms.as_deref().and_then(|t| t.fx.as_ref());
            let snapshot = |f: &stash_core::debt::ForeignDebt| (f.currency.clone(), f.micros, f.quoted, f.balance);
            if previous.map(snapshot) != fx.map(snapshot) {
                return Err(ApiError::invalid("Cannot change the conversion after recording activity."));
            }
        }
        if history && (old.amount_cents != e.amount_cents || old.updated_on != e.updated_on) {
            return Err(ApiError::invalid("Record activity to update this balance."));
        }
        if let Some(t) = terms.as_mut() { t.keep_day(old.terms.as_deref()); }
        sqlx::query_scalar("UPDATE balances SET revision=revision+1,name=$3,amount_cents=$4,updated_on=$5,terms=$6,asset_type=$7,
            opened=CASE WHEN $8 THEN opened ELSE $5 END WHERE user_id=$1 AND id=$2 RETURNING id")
            .bind(user.id).bind(id).bind(name).bind(e.amount_cents).bind(e.updated_on)
            .bind(terms.map(DbJson)).bind(e.asset_type).bind(history).fetch_one(&mut *tx).await?
    } else {
        if let Some(t) = terms.as_mut() { t.keep_day(None); }
        sqlx::query_scalar("INSERT INTO balances(user_id,name,kind,amount_cents,updated_on,opened,terms,asset_type)
            VALUES($1,$2,$3,$4,$5,$5,$6,$7) RETURNING id")
            .bind(user.id).bind(name).bind(kind).bind(e.amount_cents).bind(e.updated_on)
            .bind(terms.map(DbJson)).bind(e.asset_type).fetch_one(&mut *tx).await?
    };
    record_net(&mut tx,user.id).await?;
    tx.commit().await?;
    Ok(Json(id))
}

#[derive(Deserialize)]
pub struct Posting {
    version: i64,
    cash_id: i64,
    cash_version: i64,
    posted: NaiveDate,
    #[serde(flatten)]
    statement: Statement,
}

pub async fn post(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(p): Json<Posting>) -> Api<Json<i64>> {
    let day = today(&st.db).await?;
    let mut tx = st.db.begin().await?;
    lock(&mut tx,user.id).await?;
    let a = current(&mut tx,user.id,id,Some(p.version)).await?;
    let cash = current(&mut tx,user.id,p.cash_id,Some(p.cash_version)).await?;
    let mut t = a.terms.ok_or_else(|| ApiError::invalid("Add loan terms first."))?;
    if p.posted < a.updated_on || p.posted > day || cash.asset_type.as_deref() != Some("Cash") {
        return Err(ApiError::invalid("Select a cash balance and a posting date between the last statement and today."));
    }
    let s = p.statement;
    let (closing, remaining) = s.reconcile(&t,a.amount_cents,cash.amount_cents).map_err(ApiError::invalid)?;
    sqlx::query("INSERT INTO debt_activity(user_id,balance_id,cash_id,posted,paid,interest,fees,draw,closing,previous_date,previous_due,
        previous_cash_date,debt_revision,cash_revision)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)")
        .bind(user.id).bind(id).bind(p.cash_id).bind(p.posted).bind(s.paid).bind(s.interest)
        .bind(s.fees).bind(s.draw).bind(closing).bind(a.updated_on).bind(t.due)
        .bind(cash.updated_on).bind(a.version+1).bind(cash.version+1).execute(&mut *tx).await?;
    t.due = t.next_due(p.posted,s.paid,closing);
    sqlx::query("UPDATE balances SET revision=revision+1,amount_cents=$3,updated_on=$4,terms=$5 WHERE user_id=$1 AND id=$2")
        .bind(user.id).bind(id).bind(closing).bind(p.posted).bind(t).execute(&mut *tx).await?;
    sqlx::query("UPDATE balances SET revision=revision+1,amount_cents=$3,updated_on=$4 WHERE user_id=$1 AND id=$2")
        .bind(user.id).bind(p.cash_id).bind(remaining).bind(day).execute(&mut *tx).await?;
    record_net(&mut tx,user.id).await?;
    tx.commit().await?;
    Ok(Json(id))
}

/// Revert only while both balances are still exactly as this posting left them.
pub async fn undo(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    let mut tx = st.db.begin().await?;
    lock(&mut tx,user.id).await?;
    let (debt,cash,paid,charges,draw,date,due,cash_date): (i64,i64,i64,i64,i64,NaiveDate,Option<NaiveDate>,NaiveDate) =
        sqlx::query_as("SELECT a.balance_id,a.cash_id,a.paid,a.interest+a.fees,a.draw,a.previous_date,a.previous_due,a.previous_cash_date
            FROM debt_activity a JOIN balances b ON b.id=a.balance_id AND b.user_id=a.user_id AND b.revision=a.debt_revision
            JOIN balances c ON c.id=a.cash_id AND c.user_id=a.user_id AND c.revision=a.cash_revision
            WHERE a.user_id=$1 AND a.id=$2")
        .bind(user.id).bind(id).fetch_optional(&mut *tx).await?.ok_or_else(stale)?;
    sqlx::query("UPDATE balances SET revision=revision+1,amount_cents=amount_cents+$3,updated_on=$4,terms=terms || jsonb_build_object('due',$5::date)
        WHERE user_id=$1 AND id=$2").bind(user.id).bind(debt).bind(paid-charges-draw).bind(date).bind(due)
        .execute(&mut *tx).await?;
    sqlx::query("UPDATE balances SET revision=revision+1,amount_cents=amount_cents+$3,updated_on=$4 WHERE user_id=$1 AND id=$2")
        .bind(user.id).bind(cash).bind(paid-draw).bind(cash_date).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM debt_activity WHERE user_id=$1 AND id=$2")
        .bind(user.id).bind(id).execute(&mut *tx).await?;
    record_net(&mut tx,user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The demo's fictional loans are seeded in the migration's month: move them forward to the current month.
pub async fn refresh_demo(db: &sqlx::PgPool, uid: i64) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 AND is_demo FOR UPDATE").bind(uid).fetch_one(&mut *tx).await?;
    let months: Option<i32> = sqlx::query_scalar("SELECT ((date_part('year',d)-date_part('year',m))*12+date_part('month',d)-date_part('month',m))::int
        FROM (SELECT (now() AT TIME ZONE 'America/Toronto')::date AS d, max(updated_on) AS m
            FROM balances WHERE user_id=$1 AND terms IS NOT NULL) x").bind(uid).fetch_one(&mut *tx).await?;
    if let Some(n) = months.filter(|n| *n > 0) {
        sqlx::query("UPDATE balances SET updated_on=(updated_on+make_interval(months=>$2))::date,
            opened=(opened+make_interval(months=>$2))::date,
            terms=terms || jsonb_strip_nulls(jsonb_build_object(
                'due',((terms->>'due')::date+make_interval(months=>$2))::date,
                'term',((terms->>'term')::date+make_interval(months=>$2))::date))
            WHERE user_id=$1 AND terms IS NOT NULL").bind(uid).bind(n).execute(&mut *tx).await?;
        sqlx::query("UPDATE debt_activity SET posted=(posted+make_interval(months=>$2))::date,
            previous_date=(previous_date+make_interval(months=>$2))::date,
            previous_due=(previous_due+make_interval(months=>$2))::date,
            previous_cash_date=(previous_cash_date+make_interval(months=>$2))::date
            WHERE user_id=$1").bind(uid).bind(n).execute(&mut *tx).await?;
    }
    tx.commit().await
}
