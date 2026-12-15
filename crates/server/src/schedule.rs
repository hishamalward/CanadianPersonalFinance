use axum::{extract::State, Json};
use chrono::{Datelike, NaiveDate};
use serde::Deserialize;
use serde_json::{Value, json};
use stash_core::schedule::{Pay, Schedule};
use crate::{Api, ApiError, AppState, auth::AuthUser};

#[derive(Deserialize)]
pub struct Request { settings: Plan, revision: Option<i64> }

#[derive(Deserialize)]
#[serde(untagged)]
enum Plan {
    Scheduled(Schedule),
    Annual(Annual),
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Annual {
    pub year: i32,
    pub cents: [i64; 3],
}

pub async fn preview(State(st): State<AppState>, user: AuthUser, Json(body): Json<Request>) -> Api<Json<Value>> {
    calculate(st,user,body,false).await
}
pub async fn save(State(st): State<AppState>, user: AuthUser, Json(body): Json<Request>) -> Api<Json<Value>> {
    calculate(st,user,body,true).await
}

pub fn parse(data: &str) -> Api<Vec<Pay>> {
    serde_json::from_str(data).map_err(|_| ApiError::invalid("Unable to read the saved schedule."))
}

async fn calculate(st: AppState, user: AuthUser, body: Request, save: bool) -> Api<Json<Value>> {
    let today: NaiveDate = crate::today(&st.db).await?;
    let year = match &body.settings {
        Plan::Scheduled(s) => s.first.year(),
        Plan::Annual(a) => {
            if !(2009..=today.year()+40).contains(&a.year) || a.cents.iter().any(|v| !(0..=1_000_000_000).contains(v)) {
                return Err(ApiError::invalid("Check the plan year and annual amounts."));
            }
            a.year
        }
    };
    let mut tx = st.db.begin().await?;
    let base: Option<i32> = sqlx::query_scalar("SELECT base_year FROM room_settings WHERE user_id=$1 FOR UPDATE")
        .bind(user.id).fetch_optional(&mut *tx).await?;
    if !base.is_some_and(|y| year >= y || matches!(&body.settings, Plan::Annual(_))) { return Err(ApiError::invalid("Set opening room for this year first.")); }
    let old: Option<i64> = sqlx::query_scalar("SELECT id FROM saving_schedules WHERE user_id=$1 AND year=$2 ORDER BY id DESC LIMIT 1")
        .bind(user.id).bind(year).fetch_optional(&mut *tx).await?;
    if old != body.revision { return Err(ApiError::invalid("The plan changed in another session. Reload before saving.")); }
    let (settings,pays) = match body.settings {
        Plan::Annual(a) => (json!(a),Vec::new()),
        Plan::Scheduled(s) => {
            // Restoring a schedule after an annual-only revision must still protect elapsed paydays.
            let previous: Option<String> = sqlx::query_scalar("SELECT paydays FROM saving_schedules WHERE user_id=$1 AND year=$2 AND paydays <> '[]' ORDER BY id DESC LIMIT 1")
                .bind(user.id).bind(year).fetch_optional(&mut *tx).await?;
            let previous = previous.as_deref().map(parse).transpose()?.unwrap_or_default();
            (json!(s),s.distribute(today,&previous).map_err(ApiError::invalid)?)
        }
    };
    if save {
        sqlx::query("INSERT INTO saving_schedules(user_id,year,settings,paydays) VALUES ($1,$2,$3,$4)")
            .bind(user.id).bind(year).bind(settings.to_string()).bind(json!(pays).to_string()).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(Json(json!(pays)))
}
