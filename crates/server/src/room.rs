//! Contribution room: reads deposits and withdrawals from the ledger and applies the rules in `stash_core::room`.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{Datelike, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use stash_core::plan::{monthly_share, project_value, simulate_as_of, Account, Amount, Deposit, Inputs, Job, MonthRow, Payer, Scenario, Timeline, When, Ym};
use stash_core::room::{brackets, statutory, tax_saved, Assumptions, Bucket, Flow, Line, Plan, Room, Since};
use stash_core::Money;

use crate::auth::AuthUser;
use crate::insight::value_days;
use crate::ledger::{load_txns_cad, Fx};
use crate::{Api, ApiError, AppState};

#[derive(Serialize, sqlx::FromRow)]
struct Settings {
    base_year: i32,
    tfsa_cents: i64,
    fhsa_yearly_cents: i64,
    fhsa_lifetime_cents: i64,
    rrsp_cents: i64,
    gross_income_cents: i64,
    marginal_tax_rate: Decimal,
    employer_dcpp_cents: i64,
    province: String,
    pay_periods: i32,
    plan_per_pay_cents: i64,
    fill_order: String,
    annual_bonus_cents: i64,
    refund_to_tfsa: bool,
    employer_rrsp_pct: Decimal,
    rrsp_reserve: String,
    bonus_at_source: bool,
    bonus_to: String,
    tfsa_since: Option<i32>,
    fhsa_since: Option<i32>,
    fhsa_last_year: Option<i32>,
    tfsa_before_cents: i64,
    fhsa_before_cents: i64,
}

#[derive(Serialize, sqlx::FromRow, Default, Clone)]
struct Override {
    year: i32,
    gross_income_cents: Option<i64>,
    marginal_tax_rate: Option<Decimal>,
    new_tfsa_cents: Option<i64>,
    fhsa_limit_cents: Option<i64>,
    rrsp_cap_cents: Option<i64>,
    employer_dcpp_cents: Option<i64>,
    pay_periods: Option<i32>,
    plan_per_pay_cents: Option<i64>,
    annual_bonus_cents: Option<i64>,
    employer_rrsp_pct: Option<Decimal>,
    bonus_to: Option<String>,
}

#[derive(sqlx::FromRow)]
struct FlowRow {
    id: i64,
    date: NaiveDate,
    kind: String,
    account: String,
    account_kind: String,
    room_treatment: String,
    employer: bool,
    amount_cents: i64,
    currency: String,
}

fn assumptions(s: &Settings, overrides: &[Override], year: i32) -> Assumptions {
    let o = overrides.iter().find(|o| o.year == year).cloned().unwrap_or_default();
    let (tfsa, rrsp_cap) = statutory(year);
    let cents = |over: Option<i64>, default: Money| over.map(Money::from_cents).unwrap_or(default);
    Assumptions {
        gross_income: cents(o.gross_income_cents, Money::from_cents(s.gross_income_cents)),
        marginal_tax_rate: o.marginal_tax_rate.unwrap_or(s.marginal_tax_rate),
        new_tfsa_room: cents(o.new_tfsa_cents, tfsa),
        fhsa_annual_limit: cents(o.fhsa_limit_cents, Money::from_cents(800_000)),
        fhsa_lifetime_limit: Money::from_cents(4_000_000),
        rrsp_room_pct: Decimal::new(18, 2),
        rrsp_annual_cap: cents(o.rrsp_cap_cents, rrsp_cap),
        employer_dcpp_annual: cents(o.employer_dcpp_cents, Money::from_cents(s.employer_dcpp_cents)),
        brackets: brackets(&s.province),
        tfsa_eligible: s.tfsa_since.is_none_or(|y| year >= y),
        fhsa_open: s.fhsa_since.map_or(year >= 2023, |y| (y..=y+15).contains(&year)) && s.fhsa_last_year.is_none_or(|last| year <= last),
        ontario_year: (s.province == "ON" && year >= 2026).then_some(year),
        ontario_index_pct: Decimal::TWO,
        rrsp_earned_override: None,
    }
}

/// How many years past this one a plan runs until the user adds more.
const AHEAD: i32 = 2;

/// The plan a user starts with before saving one: the old settings as a job and deposits.
fn starting_plan(s: &Settings, overrides: &[Override], this_year: i32) -> Scenario {
    let mut jobs: Vec<Job> = vec![];
    for y in this_year..=this_year + AHEAD {
        let a = assumptions(s, overrides, y);
        let pay_periods = overrides.iter().find(|o| o.year == y).and_then(|o| o.pay_periods).unwrap_or(s.pay_periods) as u32;
        let job = Job { pension_adjustment_cents:None, name: "My job".into(), from: Some(Ym(y, 1)), to: None, salary_cents: a.gross_income.cents(), pay_periods, pension_cents: a.employer_dcpp_annual.cents() };
        match jobs.last_mut() {
            Some(last) if (last.salary_cents, last.pay_periods, last.pension_cents) == (job.salary_cents, job.pay_periods, job.pension_cents) => {}
            Some(last) => {
                last.to = Some(Ym(y - 1, 12));
                jobs.push(job);
            }
            None => jobs.push(Job { from: None, ..job }),
        }
    }
    let account = |a: &str| match a {
        "FHSA" => Some(Account::Fhsa),
        "RRSP" => Some(Account::Rrsp),
        "TFSA" => Some(Account::Tfsa),
        _ => None,
    };
    let deposit = |label: &str, payer, amount, when, into, before_tax| Deposit { day:None, prior_salary:false, label: label.into(), payer, amount, when, into, before_tax, from: None, to: None };
    let mut deposits = vec![];
    if s.plan_per_pay_cents > 0 {
        deposits.push(deposit("From each paycheque", Payer::Me, Amount::Fixed { cents: s.plan_per_pay_cents }, When::Paycheque, None, false));
    }
    if s.employer_rrsp_pct > Decimal::ZERO {
        deposits.push(deposit("Employer RRSP deposit", Payer::Employer, Amount::Salary { pct: s.employer_rrsp_pct }, When::Yearly { month: 1 }, Some(Account::Rrsp), true));
    }
    if s.annual_bonus_cents > 0 {
        let payer = if s.bonus_at_source { Payer::Employer } else { Payer::Me };
        deposits.push(deposit("Bonus", payer, Amount::Fixed { cents: s.annual_bonus_cents }, When::Yearly { month: 1 }, account(&s.bonus_to), s.bonus_at_source));
    }
    if s.refund_to_tfsa {
        deposits.push(deposit("Tax refund", Payer::Me, Amount::Refund, When::Yearly { month: 5 }, Some(Account::Tfsa), false));
    }
    Scenario { jobs, deposits, order: s.fill_order.split(',').filter_map(account).collect(), growth: Decimal::new(5, 2), ..Default::default() }
}

/// What a user's room is worked out from, whichever plan is laid over it.
struct Facts {
    s: Settings,
    overrides: Vec<Override>,
    flows: Vec<Flow>,
    today: NaiveDate,
    cutoff: NaiveDate,
}

impl Facts {
    /// The yearly room rules over the ledger. TFSA and FHSA are counted from their first year when Settings names it.
    fn rooms<'a>(&'a self, assume: &'a dyn Fn(i32) -> Assumptions) -> Plan<'a> {
        let s = &self.s;
        let since = |year: Option<i32>, before: i64| year.map(|year| Since { year, before: Money::from_cents(before) });
        Plan {
            base_year: s.base_year,
            opening: Room { tfsa: Money::from_cents(s.tfsa_cents), fhsa_yearly: Money::from_cents(s.fhsa_yearly_cents), fhsa_lifetime: Money::from_cents(s.fhsa_lifetime_cents), rrsp: Money::from_cents(s.rrsp_cents) },
            flows: &self.flows,
            assume,
            tfsa_since: since(s.tfsa_since, s.tfsa_before_cents),
            fhsa_since: since(s.fhsa_since, s.fhsa_before_cents),
        }
    }

    /// The years a plan covers: back to the starting year at most, and at least this year.
    fn span(&self, plan: &Scenario) -> (i32, i32) {
        let y = self.today.year();
        (plan.first_year.unwrap_or(y).clamp(self.s.base_year.min(y), y), plan.last_year.unwrap_or(y + AHEAD).clamp(y, y + 40))
    }

    /// The first month taken from the plan when it is laid over real deposits.
    fn next_month(&self) -> Ym {
        if self.cutoff.month() == 12 { Ym(self.cutoff.year() + 1, 1) } else { Ym(self.cutoff.year(), self.cutoff.month() + 1) }
    }

    /// Income comes from Settings before `jobs_from`, and from the plan's jobs after.
    fn assume(&self, plan: &Scenario, jobs_from: i32, year: i32) -> Assumptions {
        let mut a = assumptions(&self.s, &self.overrides, year);
        a.tfsa_eligible &= !plan.nonresident_years.contains(&year);
        if plan.nonresident_years.contains(&(year+1)) || self.s.tfsa_since.is_some_and(|start| year+1 < start) { a.new_tfsa_room = Money::ZERO; }
        if year >= jobs_from && (1..=12).any(|m| plan.job_at(Ym(year, m)).is_some()) {
            (a.gross_income, a.employer_dcpp_annual) = plan.year_income(year);
        }
        if let Some(pct) = plan.tax_index_pct {
            a.ontario_index_pct = pct;
        }
        if let Some(earned) = plan.calendars.get(&year).and_then(|c| c.earned_override) {
            a.rrsp_earned_override = Some(Money::from_cents(earned));
        }
        a
    }

    fn run(&self, plan: &Scenario, jobs_from: i32, planned_from: Ym, cutoff: NaiveDate) -> Timeline {
        let assume = |y: i32| self.assume(plan, jobs_from, y);
        let opening = self.rooms(&assume).room(self.s.base_year);
        simulate_as_of(&Inputs { base_year: self.s.base_year, opening, flows: &self.flows, scenario: plan, assume: &assume, planned_from, until: self.span(plan).1 }, cutoff)
    }

    /// What happened so far, then the plan from next month.
    fn timeline(&self, plan: &Scenario) -> Timeline {
        self.run(plan, self.today.year(), self.next_month(), self.cutoff)
    }

    /// The plan followed to the letter from its first year: the fixed target real deposits are measured against.
    fn target(&self, plan: &Scenario) -> Timeline {
        let first = self.span(plan).0;
        self.run(plan, first, Ym(first, 1), NaiveDate::from_ymd_opt(first - 1, 12, 31).unwrap())
    }
}

#[derive(Deserialize)]
pub struct YearQuery {
    tracking: Option<bool>,
    year: Option<i32>,
    as_of: Option<NaiveDate>,
    /// "What if I put this many more dollars in my RRSP?"
    extra: Option<Decimal>,
    stress: Option<Decimal>,
    compare_reserve: Option<Decimal>,
    /// A saved plan to look at instead of the user's own.
    plan: Option<i64>,
}

pub async fn get(State(st): State<AppState>, user: AuthUser, Query(q): Query<YearQuery>) -> Api<Json<Value>> {
    view(&st, &user, q, None).await
}

/// The same page worked out with a plan that is not saved.
pub async fn try_plan(State(st): State<AppState>, user: AuthUser, Query(q): Query<YearQuery>, Json(plan): Json<Scenario>) -> Api<Json<Value>> {
    plan.check().map_err(ApiError::invalid)?;
    view(&st, &user, q, Some(plan)).await
}

#[derive(Deserialize)]
pub struct HistoryPreference { start: Option<i32> }

pub async fn set_history(State(st): State<AppState>, user: AuthUser, Json(body): Json<HistoryPreference>) -> Api<StatusCode> {
    let now = crate::today(&st.db).await?.year();
    if body.start.is_some_and(|y| !(2009..=now).contains(&y)) {
        return Err(ApiError::invalid("Choose a history year from 2009 through this year."));
    }
    let r = sqlx::query("UPDATE room_settings SET history_start=$1 WHERE user_id=$2")
        .bind(body.start).bind(user.id).execute(&st.db).await?;
    if r.rows_affected()==0 { return Err(ApiError::not_found()); }
    Ok(StatusCode::NO_CONTENT)
}

async fn activity(st: &AppState,user: &AuthUser,today: NaiveDate) -> Api<(Vec<Flow>,Vec<FlowRow>,Fx)> {
    let rows: Vec<FlowRow> = sqlx::query_as(
        "SELECT t.id, t.date, t.kind, a.name AS account, a.kind AS account_kind, t.room_treatment, t.employer, t.amount_cents, t.currency FROM transactions t JOIN accounts a ON a.id = t.account_id \
         WHERE t.user_id = $1 AND t.date <= $2 AND t.kind IN ('DEPOSIT','WITHDRAWAL') AND a.kind IN ('TFSA','RRSP','FHSA','DCPP','NON_REG') ORDER BY t.date DESC, t.id DESC",
    )
    .bind(user.id)
    .bind(today)
    .fetch_all(&st.db)
    .await?;
    let fx = Fx::load(&st.db).await?;
    let cad = |r: &FlowRow| Money::from_dollars(Money::from_cents(r.amount_cents).abs().dollars() * fx.to_cad(&r.currency, r.date));
    let flows: Vec<Flow> = rows
        .iter().rev().filter(|r| matches!(r.room_treatment.as_str(),"cash"|"rrsp_to_fhsa"))
        .map(|r| Flow {
            year: r.date.year(),
            month: r.date.month(),
            day: r.date.day(),
            deposit: r.kind == "DEPOSIT",
            amount: cad(r),
            untaxed: r.employer,
            fhsa_transfer: r.room_treatment == "rrsp_to_fhsa",
            bucket: match (r.account_kind.as_str(), r.employer) {
                ("TFSA", _) => Bucket::Tfsa,
                ("FHSA", _) => Bucket::Fhsa,
                ("RRSP", true) => Bucket::RrspEmployer,
                ("RRSP", false) => Bucket::Rrsp,
                ("DCPP", _) => Bucket::Dcpp,
                _ => Bucket::NonSheltered,
            },
        })
        .collect();

    Ok((flows,rows,fx))
}

async fn load_facts(st: &AppState, user: &AuthUser, today: NaiveDate, cutoff: NaiveDate) -> Api<Option<(Facts,Vec<FlowRow>,Fx)>> {
    let settings: Option<Settings> = sqlx::query_as(
        "SELECT base_year, tfsa_cents, fhsa_yearly_cents, fhsa_lifetime_cents, rrsp_cents, gross_income_cents, marginal_tax_rate, employer_dcpp_cents, province, pay_periods, plan_per_pay_cents, fill_order, annual_bonus_cents, refund_to_tfsa, employer_rrsp_pct, rrsp_reserve, bonus_at_source, bonus_to, tfsa_since, fhsa_since, tfsa_before_cents, fhsa_before_cents, fhsa_last_year FROM room_settings WHERE user_id = $1",
    )
    .bind(user.id)
    .fetch_optional(&st.db)
    .await?;
    let Some(s) = settings else {
        return Ok(None);
    };
    let overrides: Vec<Override> =
        sqlx::query_as("SELECT year, gross_income_cents, marginal_tax_rate, new_tfsa_cents, fhsa_limit_cents, rrsp_cap_cents, employer_dcpp_cents, pay_periods, plan_per_pay_cents, annual_bonus_cents, employer_rrsp_pct, bonus_to FROM room_overrides WHERE user_id = $1").bind(user.id).fetch_all(&st.db).await?;
    let (flows,rows,fx) = activity(st,user,cutoff).await?;
    Ok(Some((Facts {s,overrides,flows,today,cutoff},rows,fx)))
}

#[derive(Deserialize,Serialize, Clone)]
struct Target {
    date: NaiveDate,
    amounts: [i64;5],
}

fn target_rows(facts: &Facts, scenario: &Scenario) -> Vec<Target> {
    let goal = facts.target(scenario);
    let (first,last) = facts.span(scenario);
    let mut targets = Vec::new();
    let amounts = |r: &MonthRow, pension| [r.fhsa.cents(),(r.rrsp+r.rrsp_employer).cents(),r.tfsa.cents(),pension,r.non_reg.cents()];
    for m in goal.months.iter().filter(|m| (first..=last).contains(&m.year)) {
        let date = NaiveDate::from_ymd_opt(m.year,m.month,1).unwrap();
        let pension = scenario.job_at(Ym(m.year,m.month)).map_or(0,|j| monthly_share(Money::from_cents(j.pension_cents),m.month).cents());
        // Monthly rules have always been due in the current month.
        let values = if goal.calendars.contains_key(&m.year) { [0,0,0,pension,0] } else { amounts(m,pension) };
        targets.push(Target {date,amounts:values});
    }
    for (year,calendar) in &goal.calendars {
        if (first..=last).contains(year) {
            targets.extend(calendar.events.iter().map(|e| Target {date:e.date,amounts:amounts(&e.allocation,0)}));
        }
    }
    targets
}

fn target_parts<'a>(rows: impl Iterator<Item=&'a Target>) -> (Value,Money) {
    let mut totals = [0i64;5];
    for row in rows { for (v,amount) in totals.iter_mut().zip(row.amounts) { *v += amount; } }
    (json!({"fhsa": totals[0], "rrsp": totals[1], "tfsa": totals[2], "pension": totals[3], "non_reg": totals[4]}), Money::from_cents(totals.iter().sum()))
}

async fn view(st: &AppState, user: &AuthUser, q: YearQuery, tried: Option<Scenario>) -> Api<Json<Value>> {
    let today: NaiveDate = crate::today(&st.db).await?;
    let cutoff = q.as_of.filter(|d| (2009..=2100).contains(&d.year())).unwrap_or(today);
    let this_year = today.year();
    let Some((facts,rows,fx)) = load_facts(st,user,today,cutoff).await? else {
        let (flows,_,_) = activity(st,user,today).await?;
        let mut history = std::collections::BTreeMap::new();
        for f in flows.iter().filter(|f| f.deposit && !f.fhsa_transfer) {
            let values = history.entry(f.year).or_insert([[0i64;5];12]);
            let n = match f.bucket { Bucket::Fhsa=>0,Bucket::Rrsp|Bucket::RrspEmployer=>1,Bucket::Tfsa=>2,Bucket::Dcpp=>3,Bucket::NonSheltered=>4 };
            values[(f.month-1) as usize][n] += f.amount.cents();
        }
        return Ok(Json(json!({ "configured": false, "this_year": this_year, "history": history })));
    };
    let (s, overrides, flows) = (&facts.s, &facts.overrides, &facts.flows);
    let cad = |r: &FlowRow| Money::from_dollars(Money::from_cents(r.amount_cents).abs().dollars() * fx.to_cad(&r.currency, r.date));
    let saved: Vec<(i64, String, String, bool)> = sqlx::query_as("SELECT id, name, plan, is_current FROM room_plans WHERE user_id = $1 ORDER BY id").bind(user.id).fetch_all(&st.db).await?;

    // Deposits from before the starting year are still shown, without room: only the ledger knows those years.
    let mut first_year = rows.last().map_or(s.base_year, |r| r.date.year().min(s.base_year));

    // Read everything first: the math below borrows closures that cannot wait on the database.
    let txns = load_txns_cad(&st.db, user.id, &fx).await?;
    let days = value_days(&st.db, &txns, &fx, today).await?;

    // The plan in view: one being tried, the saved one asked for, the user's own, or the starting plan.
    let stored = |text: &str| serde_json::from_str::<Scenario>(text).map_err(|_| ApiError::invalid("The saved scenario could not be read."));
    let chosen = saved.iter().find(|p| Some(p.0) == q.plan).or_else(|| saved.iter().find(|p| p.3));
    let trying = tried.is_some();
    let scenario = match tried { Some(s) => s,None => chosen.map(|p| stored(&p.2)).transpose()?.unwrap_or_else(|| starting_plan(s, overrides, this_year)) };
    let (plan_from, until) = facts.span(&scenario);
    if q.tracking==Some(true) {
        if let Some(past) = q.year.filter(|y| (2009..=this_year).contains(y)) {
            first_year = first_year.min(past);
        }
    }
    // Limit the display only. All flows still feed the room and carry-forward calculations.
    let history_start: Option<i32> = if q.tracking == Some(true) && !trying {
        sqlx::query_scalar("SELECT history_start FROM room_settings WHERE user_id=$1")
            .bind(user.id).fetch_one(&st.db).await?
    } else { None };
    first_year = history_start.unwrap_or(first_year);
    let year = q.year.unwrap_or(this_year).clamp(first_year, until);

    let tracking = q.tracking == Some(true) && !trying;
    let frozen: Option<String> = if let Some(p) = chosen.filter(|_| !trying && !tracking) {
        sqlx::query_scalar("SELECT targets FROM room_plan_revisions WHERE user_id=$1 AND plan_id=$2 ORDER BY id DESC LIMIT 1").bind(user.id).bind(p.0).fetch_optional(&st.db).await?
    } else { None };
    let mut targets: Vec<Target> = match frozen {
        Some(data) => serde_json::from_str(&data).map_err(|_| ApiError::invalid("Could not read the saved targets."))?,
        None if tracking => Vec::new(),
        None => target_rows(&facts,&scenario),
    };
    let mut schedules = Vec::<Value>::new();
    let mut scheduled_years = Vec::new();
    let mut annual = std::collections::BTreeMap::new();
    if tracking {
        let mut versions: Vec<(i64,i32,chrono::DateTime<Utc>,String,String)> = sqlx::query_as(
            "SELECT id, year, saved_at, settings, paydays FROM saving_schedules WHERE user_id=$1 ORDER BY year DESC,id DESC")
            .bind(user.id).fetch_all(&st.db).await?;
        if user.is_demo && versions.is_empty() {
            let settings = stash_core::schedule::Schedule {
                first: NaiveDate::from_ymd_opt(this_year,1,8).unwrap(),
                method: stash_core::schedule::Method::Proportional,
                order: [0,1,2], cents: [800_000,1_200_000,600_000],
            };
            let pays = settings.distribute(today,&[]).map_err(ApiError::invalid)?;
            versions.push((0,this_year,settings.first.and_hms_opt(12,0,0).unwrap().and_utc(),json!(settings).to_string(),json!(pays).to_string()));
        }
        for (id,y,saved_at,settings,data) in versions {
            let latest = scheduled_years.last() != Some(&y);
            if latest {
                scheduled_years.push(y);
                if history_start.is_none() { first_year = first_year.min(y); }
                if data == "[]" {
                    let target: crate::schedule::Annual = serde_json::from_str(&settings)
                        .map_err(|_| ApiError::invalid("Unable to read annual targets."))?;
                    annual.insert(y,target.cents);
                }
                targets.extend(crate::schedule::parse(&data)?.into_iter().map(|p| Target {date:p.date, amounts:[p.amounts[0],p.amounts[1],p.amounts[2],0,0]}));
            }
            if y==year || (y==year-1 && latest) {
                let config: Value = serde_json::from_str(&settings).map_err(|_| ApiError::invalid("Unable to read schedule settings."))?;
                schedules.push(json!({"id":id,"year":y,"saved_at":saved_at,"settings":config,"pays":crate::schedule::parse(&data)?}));
            }
        }
    }
    let assume = |y: i32| facts.assume(&scenario, this_year, y);
    let plan = facts.rooms(&assume);
    let (t,next) = (facts.timeline(&scenario), facts.next_month());
    let row = |y: i32| t.years.iter().find(|r| r.year == y);
    let mut summary = plan.year_through(year, if year == cutoff.year() { cutoff.month() } else { 12 });
    // A year still to come is the plan's: room on January 1 and what the plan puts in.
    if let Some(r) = row(year).filter(|_| year > this_year) {
        let line = |start: Money, end: Money| Line { room: start, used: start - end, remaining: end };
        (summary.tfsa, summary.fhsa_yearly, summary.fhsa_lifetime, summary.rrsp) = (line(r.start.tfsa, r.end.tfsa), line(r.start.fhsa_yearly, r.end.fhsa_yearly), line(summary.assumptions.fhsa_lifetime_limit, r.end.fhsa_lifetime), line(r.start.rrsp, r.end.rrsp));
    }

    if !summary.assumptions.fhsa_open { summary.fhsa_lifetime.remaining = Money::ZERO; }

    // Deposits the user may need to mark as paid in before tax: this year's RRSP and FHSA ones, plus the RRSP's January and February that follow.
    let rrsp_deposits: Vec<Value> = rows
        .iter()
        .filter(|r| r.kind == "DEPOSIT" && r.room_treatment == "cash" && ((matches!(r.account_kind.as_str(), "RRSP" | "FHSA") && r.date.year() == year) || (r.account_kind == "RRSP" && r.date.year() == year + 1 && r.date <= stash_core::room::rrsp_deadline(year + 1))))
        .map(|r| json!({ "id": r.id, "date": r.date, "account": r.account, "amount_cents": cad(r), "employer": r.employer }))
        .collect();

    // Deposits month by month: the calendar year, then the January and February that still count for this year's RRSP.
    let real = |b: Bucket, y: i32, m: u32| flows.iter().filter(|f| f.deposit && !f.fhsa_transfer && f.bucket == b && f.year == y && f.month == m).map(|f| f.amount).sum::<Money>();
    let months: Vec<Value> = (0..14u32)
        .map(|i| {
            let (y, m, late) = if i < 12 { (year, i + 1, false) } else { (year + 1, i - 11, true) };
            let ahead = t.forecast.iter().find(|r| r.year == y && r.month == m);
            let zero_late = |v: Money| if late { Money::ZERO } else { v };
            json!({
                "month": format!("{y}-{m:02}"),
                "tfsa": zero_late(real(Bucket::Tfsa, y, m)),
                "fhsa": zero_late(real(Bucket::Fhsa, y, m)),
                "rrsp": real(Bucket::Rrsp, y, m) + real(Bucket::RrspEmployer, y, m),
                "pension": zero_late(real(Bucket::Dcpp, y, m)),
                "non_reg": zero_late(real(Bucket::NonSheltered, y, m)),
                "pending": ahead,
                "pension_forecast": ahead.filter(|_| Ym(y,m) >= next).and_then(|_| scenario.job_at(Ym(y, m))).map_or(0, |j| monthly_share(Money::from_cents(j.pension_cents),m).cents()),
                "planned": ahead.map_or(Money::ZERO, |r| if late { r.rrsp + r.rrsp_employer } else { r.total() }),
            })
        })
        .collect();

    // Where the refund comes from, bracket by bracket, and what a further RRSP deposit would add.
    let mut tax_a = assume(year);
    tax_a.gross_income += Money::from_cents(scenario.calendars.get(&year).map_or(0, |c| c.other_income));
    let claim = row(year);
    let net_claim = claim.map_or(Money::ZERO, |r| (r.claim_rrsp + r.claim_fhsa - r.before_tax).max(Money::ZERO));
    let slices = tax_a.brackets.filter(|_| tax_a.ontario_year.is_none()).map(|b| tax_saved(tax_a.gross_income, net_claim, b)).unwrap_or_default();
    let extra = q.extra.filter(|e| *e > Decimal::ZERO && *e <= Decimal::from(1_000_000)).map(Money::from_dollars);
    let what_if = extra.map(|extra| {
        let more: Money = if tax_a.ontario_year.is_some() {
            let (claimed, untaxed) = claim.map_or((Money::ZERO,Money::ZERO),|r| (r.claim_rrsp + r.claim_fhsa,r.before_tax));
            stash_core::plan::refund(&tax_a,claimed+extra,untaxed) - stash_core::plan::refund(&tax_a,claimed,untaxed)
        } else { match tax_a.brackets {
            Some(b) => tax_saved(tax_a.gross_income - net_claim, extra, b).iter().map(|(amount, rate)| amount.mul_ratio(*rate, Decimal::ONE)).sum(),
            None => extra.mul_ratio(tax_a.marginal_tax_rate, Decimal::ONE),
        } };
        json!({ "extra_cents": extra, "refund_more_cents": more, "cost_cents": extra - more, "over_room_cents": (extra - summary.rrsp.remaining).max(Money::ZERO) })
    });

    // Value month by month: what the accounts were worth at each month end, then the plan's deposits growing at the assumed rate.
    let (mut put_in, mut labels, mut worth, mut paid) = (Money::ZERO, vec![], vec![], vec![]);
    for (i, d) in days.iter().enumerate() {
        put_in += d.flow;
        if days.get(i + 1).is_none_or(|next| next.date.month() != d.date.month()) {
            labels.push(format!("{}-{:02}", d.date.year(), d.date.month()));
            worth.push(d.value);
            paid.push(put_in);
        }
    }
    let ahead: Vec<&MonthRow> = t.forecast.iter().filter(|m| m.year <= until).collect();
    let pension = |m: &MonthRow| scenario.job_at(Ym(m.year, m.month)).map_or(Money::ZERO, |j| monthly_share(Money::from_cents(j.pension_cents),m.month));
    let upcoming_pension = |m: &MonthRow| if Ym(m.year, m.month) >= next { pension(m) } else { Money::ZERO };
    let deposits: Vec<Money> = ahead.iter().map(|m| m.total() + upcoming_pension(m)).collect();
    let actual = labels.len();
    let grown = |rate: Decimal| worth.iter().copied().chain(project_value(worth.last().copied().unwrap_or_default(), &deposits, rate)).collect::<Vec<_>>();
    let band = Decimal::new(2, 2);
    let value = grown(scenario.growth);
    labels.extend(ahead.iter().map(|m| format!("{}-{:02}", m.year, m.month)));
    for d in &deposits {
        put_in += *d;
        paid.push(put_in);
    }
    let value_in_december = |y: i32| labels.iter().rposition(|l| *l == format!("{y}-12")).map(|i| value[i]);

    // Every year with deposits, then the years the plan projects. Years the plan covers also get its target:
    // the whole year's, and the part of it due by now, with running totals of both.
    let counted = |since: Option<i32>, y: i32| y >= s.base_year || since.is_some_and(|from| y >= from);
    let (mut cum_total, mut cum_full) = (Money::ZERO, Money::ZERO);
    let years: Vec<Value> = (first_year..=until)
        .map(|y| {
            let (mut c, w) = (plan.by_bucket(true, y), plan.by_bucket(false, y));
            c.fhsa = c.fhsa - flows.iter().filter(|f| f.fhsa_transfer && f.year == y).map(|f|f.amount).sum::<Money>();
            let parts = |months: &[&MonthRow], pension_sum: Money| {
                let sum = |f: &dyn Fn(&MonthRow) -> Money| months.iter().map(|m| f(m)).sum::<Money>();
                (json!({ "fhsa": sum(&|m| m.fhsa), "rrsp": sum(&|m| m.rrsp + m.rrsp_employer), "tfsa": sum(&|m| m.tfsa), "pension": pension_sum, "non_reg": sum(&|m| m.non_reg) }), sum(&|m| m.total()) + pension_sum)
            };
            let remaining: Vec<_> = ahead.iter().copied().filter(|m| m.year == y).collect();
            let (p, plan_total) = parts(&remaining, remaining.iter().map(|m| upcoming_pension(m)).sum());
            let total = c.total();
            let withdrawn = w.total();
            let r = row(y);
            let mut out = json!({
                "year": y, "kind": if y < this_year { "actual" } else if y == this_year { "partial" } else { "projected" },
                // An employer deposit into the RRSP is an RRSP deposit: it uses that year's room like any other.
                "fhsa": c.fhsa, "rrsp": c.rrsp + c.rrsp_employer, "tfsa": c.tfsa, "pension": c.dcpp, "non_reg": c.non_sheltered, "total": total,
                "plan": p, "plan_total": plan_total, "withdrawn": withdrawn, "net": total - withdrawn,
                "refund": r.map(|r| r.refund), "value": value_in_december(y),
                "left": r.map(|r| json!({ "tfsa": r.end.tfsa, "fhsa": if assume(y).fhsa_open {r.end.fhsa_lifetime} else {Money::ZERO}, "rrsp": r.end.rrsp })),
                "fhsa_left": counted(s.fhsa_since, y).then(|| if !assume(y).fhsa_open { Some(Money::ZERO) } else if y > this_year { r.map(|r| r.end.fhsa_lifetime) } else { Some(plan.year(y).fhsa_lifetime.remaining) }).flatten(),
            });
            if let Some(&[fhsa,rrsp,tfsa]) = annual.get(&y) {
                let goal = Money::from_cents(fhsa+rrsp+tfsa);
                out["annual_only"] = json!(true);
                out["target"] = json!({"fhsa":fhsa,"rrsp":rrsp,"tfsa":tfsa,"pension":0,"non_reg":0});
                out["target_total"] = json!(goal);
                if cutoff.year() > y || (cutoff.year()==y && cutoff.month()==12 && cutoff.day()==31) {
                    out["due"] = out["target"].clone();
                    out["due_total"] = json!(goal);
                    out["gap"] = json!(total-goal);
                }
            } else if targets.iter().any(|e| e.date.year() == y) {
                let of_year = || targets.iter().filter(|e| e.date.year() == y);
                let (target,target_total) = target_parts(of_year());
                let (due,due_total) = target_parts(of_year().filter(|e| e.date <= cutoff));
                // Up to this year the running plan is what was due by now; later years add each whole year.
                let cum_target = if y > this_year { cum_full + target_total } else { cum_full + due_total };
                cum_full += target_total;
                (out["target"], out["target_total"], out["cum_target"]) = (target, json!(target_total), json!(cum_target));
                if y <= this_year {
                    cum_total += total;
                    (out["due"], out["due_total"], out["gap"], out["cum_total"]) = (due, json!(due_total), json!(total - due_total), json!(cum_total));
                }
            }
            out
        })
        .collect();
    let so_far = |key: &str| years.iter().filter(|y| y["kind"] != "projected").filter_map(|y| y[key].as_i64()).sum::<i64>();
    let totals: Value = ["fhsa", "rrsp", "tfsa", "pension", "non_reg", "total", "withdrawn", "net", "refund", "due_total", "gap"].iter().map(|key| (key.to_string(), json!(so_far(key)))).collect::<serde_json::Map<_, _>>().into();

    // Saved plans side by side, over the years the plan covers.
    let plans: Vec<Value> = saved
        .iter().filter(|_| !tracking)
        .map(|(id, name, text, current)| {
            let other = stored(text)?;
            let pension = |year| (1..=12).filter_map(|m| other.job_at(Ym(year,m)).filter(|_| Ym(year,m)>=next).map(|j| monthly_share(Money::from_cents(j.pension_cents),m))).sum::<Money>() + plan.by_bucket(true,year).dcpp;
            let years: Vec<Value> = facts.timeline(&other).years.iter().filter(|r| r.year >= plan_from).map(|r| json!({ "year": r.year, "put_in": r.fhsa + r.rrsp + r.rrsp_employer + r.tfsa + r.non_reg - r.fhsa_transfers + pension(r.year), "non_reg": r.non_reg, "refund": r.refund, "rrsp_low": r.rrsp_low, "carried": r.carried_rrsp + r.carried_fhsa })).collect();
            Ok(json!({ "id": id, "name": name, "current": current, "years": years }))
        })
        .collect::<Api<_>>()?;

    let stress = q.stress.filter(|v| *v >= Decimal::ZERO && *v <= Decimal::from(100_000_000)).map(Money::from_dollars);
    let shortfall_test = |r: &stash_core::plan::YearRow, deduction: Money| {
        Money::from_cents(scenario.calendars[&year].tax_adjustment)
            + stash_core::plan::refund(&tax_a,deduction.min(r.claimable_rrsp + r.claimable_fhsa),r.before_tax) - r.payroll_relief
    };
    let mut comparisons = Vec::new();
    let mut strategy_comparisons = Vec::new();
    if !tracking && scenario.calendars.contains_key(&year) {
        use stash_core::calendar::Policy;
        for policy in [Policy::Baseline, Policy::BaselineRefund, Policy::Full] {
            let mut alternative = scenario.clone();
            if let Some(r) = q.compare_reserve {
                alternative.reserve_expected_employer.remove(&year);
                alternative.rrsp_reserve_cents.insert(year,dollars(r,"Comparison reserve")?);
            }
            alternative.calendars.get_mut(&year).unwrap().policy = policy;
            let projection = facts.timeline(&alternative);
            if let (Some(o), Some(r)) = (projection.calendars.get(&year), projection.years.iter().find(|r| r.year == year)) {
                comparisons.push(json!({ "policy": policy, "basis": o.basis, "rrsp": o.requested_rrsp,
                    "fhsa": o.requested_fhsa, "relief": r.payroll_relief, "settlement": r.refund,
                    "contributions": r.rrsp + r.rrsp_employer + r.fhsa - r.fhsa_transfers + r.tfsa + r.non_reg + plan.by_bucket(true,year).dcpp + (1..=12).filter_map(|m| alternative.job_at(Ym(year,m)).filter(|_| Ym(year,m)>=next).map(|j|monthly_share(Money::from_cents(j.pension_cents),m))).sum::<Money>(), "stress": stress.map(|v| shortfall_test(r,v)), "converged": o.converged }));
            }
        }
        for (label, reserve_flag) in [("A", true), ("C", false)] {
            let mut alt = scenario.clone();
            if reserve_flag {
                if !alt.rrsp_reserve_cents.contains_key(&year) {
                    alt.reserve_expected_employer.insert(year);
                }
            } else {
                alt.reserve_expected_employer.remove(&year);
                alt.rrsp_reserve_cents.remove(&year);
            }
            let proj = facts.timeline(&alt);
            if let (Some(o), Some(r)) = (proj.calendars.get(&year), proj.years.iter().find(|r| r.year == year)) {
                let next_rrsp = proj.years.iter().find(|nr| nr.year == year + 1).map(|nr| nr.start.rrsp);
                strategy_comparisons.push(json!({
                    "strategy": label, "reserve": r.rrsp_reserve, "fhsa": r.fhsa - r.fhsa_transfers,
                    "rrsp": r.rrsp, "rrsp_employer": r.rrsp_employer, "tfsa": r.tfsa,
                    "requested": o.requested_rrsp + o.requested_fhsa, "relief": r.payroll_relief,
                    "settlement": r.refund, "next_rrsp_room": next_rrsp,
                }));
            }
        }
    }
    // Keep receipts on their posted dates. A late receipt catches up without rewriting a prior payday.
    let mut dated = std::collections::BTreeMap::<NaiveDate, ([i64; 5], [i64; 5])>::new();
    for event in targets.iter().filter(|e| e.date.year() == year) {
        if event.amounts.iter().any(|n| *n != 0) {
            let planned = &mut dated.entry(event.date).or_default().0;
            for (part, n) in planned.iter_mut().zip(event.amounts.iter()) {
                *part += *n;
            }
        }
    }
    for f in flows.iter().filter(|f| f.year == year && f.deposit && !f.fhsa_transfer) {
        if let Some(date) = NaiveDate::from_ymd_opt(year, f.month, f.day) {
            let n = match f.bucket { Bucket::Fhsa=>0,Bucket::Rrsp|Bucket::RrspEmployer=>1,Bucket::Tfsa=>2,Bucket::Dcpp=>3,Bucket::NonSheltered=>4 };
            dated.entry(date).or_default().1[n] += f.amount.cents();
        }
    }
    let (mut planned, mut posted) = (0i64, 0i64);
    let progress: Vec<Value> = dated.into_iter().map(|(date,(scheduled,recorded))| {
        let target = scheduled.iter().sum::<i64>();
        let actual = recorded.iter().sum::<i64>();
        planned += target;
        posted += actual;
        json!({"date":date,"scheduled":scheduled,"recorded":recorded,"target":target,"actual":actual,"planned":planned,"posted":posted})
    }).collect();
    let mut active_calendar = t.calendars.get(&year).cloned();
    if let (Some(o), Some(r), Some(amount)) = (&mut active_calendar, claim, stress) {
        o.stress_settlement = Some(shortfall_test(r,amount).cents());
    }
    let tracked = year >= s.base_year;
    if tracking {
        return Ok(Json(json!({
            "configured": true, "today": today, "as_of": cutoff, "this_year": this_year,
            "year": year, "first_year": first_year, "history_start": history_start, "until": until,
            "tracked": tracked, "tracked_tfsa": counted(s.tfsa_since,year), "tracked_fhsa": counted(s.fhsa_since,year),
            "nonresident": scenario.nonresident_years.contains(&year),
            "settings": s, "summary": summary, "years": years, "totals": totals, "months": months,
            "schedules": schedules, "scheduled_years": scheduled_years, "progress": progress,
            "transfer_review": rows.iter().filter(|r| r.room_treatment=="review" && r.date.year()==year).count()
        })));
    }
    Ok(Json(json!({
        "as_of": cutoff,
        "today": today,
        "transfer_review": rows.iter().filter(|r| r.room_treatment == "review" && r.date.year() == year).count(),
        "schedules":schedules, "scheduled_years":scheduled_years, "progress": progress, "calendar": active_calendar, "comparisons": comparisons, "strategy_comparisons": strategy_comparisons,
        "months": months,
        "tax": { "ontario_year": tax_a.ontario_year, "ontario_index_pct": tax_a.ontario_index_pct, "liability": tax_a.ontario_year.zip(claim).map(|(version,r)| stash_core::income_tax::ontario_indexed(version,r.income,r.before_tax + Money::from_cents(scenario.calendars.get(&year).map_or(0, |c| c.other_income)),r.claim_rrsp + r.claim_fhsa,tax_a.ontario_index_pct)), "province": s.province, "deductible_cents": net_claim, "slices": slices.iter().map(|(amount, rate)| json!({ "cents": amount, "rate": rate })).collect::<Vec<_>>() },
        "claim": claim,
        "what_if": what_if,
        "years": years,
        "totals": totals,
        "value": { "months": labels, "value": value, "low": grown(scenario.growth - band), "high": grown(scenario.growth + band), "put_in": paid, "actual": actual },
        "timeline": t.months.iter().filter(|m| m.year >= plan_from && m.year <= until).collect::<Vec<_>>(),
        "timeline_years": t.years.iter().filter(|r| r.year >= plan_from).collect::<Vec<_>>(),
        "year_end": row(year).map(|r| json!({ "tfsa": r.end.tfsa, "fhsa": r.end.fhsa_yearly, "rrsp": r.end.rrsp })),
        "next_year": row(this_year + 1).map(|r| json!({ "year": r.year, "tfsa": r.start.tfsa, "fhsa": r.start.fhsa_yearly, "rrsp": r.start.rrsp })),
        "planner": tracked.then(|| json!({
            "step": plan.step_into(year.min(this_year + 1)),
            "history": (s.base_year..=year.min(this_year)).map(|y| {
                let s = plan.year(y);
                json!({ "year": y, "tfsa": s.tfsa, "tfsa_out": s.withdrawals.tfsa, "fhsa": s.fhsa_yearly, "rrsp": s.rrsp })
            }).collect::<Vec<_>>(),
        })),
        "scenario": scenario,
        "plan_id": chosen.map(|p| p.0),
        "trying": trying,
        "plans": plans,
        "configured": true,
        "this_year": this_year,
        "until": until,
        "plan_from": plan_from,
        "tracked_tfsa": counted(s.tfsa_since, year),
        "tracked_fhsa": counted(s.fhsa_since, year),
        "year": year,
        "first_year": first_year,
        "tracked": tracked,
        "settings": s,
        "override": overrides.iter().find(|o| o.year == year),
        "summary": summary,
        "rrsp_deposits": rrsp_deposits,
    })))
}

#[derive(Deserialize)]
pub struct SavePlan {
    name: String,
    plan: Scenario,
    /// Make this the user's own plan.
    #[serde(default)]
    current: bool,
}

/// Saves a plan, new or existing. A user's first plan becomes their own plan.
async fn save_plan(st: &AppState, user: &AuthUser, id: Option<i64>, mut b: SavePlan) -> Api<Json<Value>> {
    let name = b.name.trim();
    if name.is_empty() || name.len() > 40 {
        return Err(ApiError::invalid("A plan needs a name of up to 40 characters."));
    }
    b.plan.check().map_err(ApiError::invalid)?;
    let today: NaiveDate = crate::today(&st.db).await?;
    let (facts,_,_) = load_facts(st,user,today,today).await?.ok_or_else(|| if id.is_some() { ApiError::not_found() } else { ApiError::invalid("Set your opening room before saving a plan.") })?;
    let (first,last) = facts.span(&b.plan);
    b.plan.first_year = Some(first);
    b.plan.last_year = Some(last);
    let mut targets = target_rows(&facts,&b.plan);
    let text = serde_json::to_string(&b.plan).map_err(|e| ApiError::invalid(e.to_string()))?;
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(user.id).execute(&mut *tx).await?;
    let (count, has_current): (i64, bool) = sqlx::query_as("SELECT count(*), COALESCE(bool_or(is_current), false) FROM room_plans WHERE user_id = $1").bind(user.id).fetch_one(&mut *tx).await?;
    if id.is_none() && count >= 12 {
        return Err(ApiError::invalid("That is the most plans you can keep. Delete one first."));
    }
    let current = b.current || !has_current;
    if current {
        sqlx::query("UPDATE room_plans SET is_current = false WHERE user_id = $1").bind(user.id).execute(&mut *tx).await?;
    }
    let saved: Option<(i64,)> = match id {
        // An existing plan stays the user's own unless another is being promoted.
        Some(id) => sqlx::query_as("UPDATE room_plans SET name = $1, plan = $2, is_current = is_current OR $3 WHERE id = $4 AND user_id = $5 RETURNING id").bind(name).bind(&text).bind(current).bind(id).bind(user.id).fetch_optional(&mut *tx).await?,
        None => sqlx::query_as("INSERT INTO room_plans (user_id, name, plan, is_current) VALUES ($1, $2, $3, $4) RETURNING id").bind(user.id).bind(name).bind(&text).bind(current).fetch_optional(&mut *tx).await?,
    };
    let Some((id,)) = saved else { return Err(ApiError::not_found()) };
    let previous: Option<String> = sqlx::query_scalar("SELECT targets FROM room_plan_revisions WHERE user_id=$1 AND plan_id=$2 ORDER BY id DESC LIMIT 1").bind(user.id).bind(id).fetch_optional(&mut *tx).await?;
    if let Some(data) = previous {
        let original: Vec<Target> = serde_json::from_str(&data).map_err(|_| ApiError::invalid("Could not read the previous plan revision."))?;
        let recorded_years: std::collections::BTreeSet<_> = original.iter().map(|e|e.date.year()).collect();
        targets.retain(|e| e.date > today || !recorded_years.contains(&e.date.year()));
        targets.extend(original.into_iter().filter(|e| e.date <= today));
    }
    let frozen = serde_json::to_string(&targets).map_err(|e| ApiError::invalid(e.to_string()))?;
    sqlx::query("INSERT INTO room_plan_revisions(user_id,plan_id,plan,targets) VALUES ($1,$2,$3,$4)").bind(user.id).bind(id).bind(&text).bind(frozen).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id })))
}

pub async fn create_plan(State(st): State<AppState>, user: AuthUser, Json(b): Json<SavePlan>) -> Api<Json<Value>> {
    save_plan(&st, &user, None, b).await
}

pub async fn put_plan(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<SavePlan>) -> Api<Json<Value>> {
    save_plan(&st, &user, Some(id), b).await
}

pub async fn delete_plan(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    let n = sqlx::query("DELETE FROM room_plans WHERE id = $1 AND user_id = $2").bind(id).bind(user.id).execute(&st.db).await?.rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

fn dollars(v: Decimal, what: &str) -> Api<i64> {
    if v.is_sign_negative() || v > Decimal::from(100_000_000) {
        return Err(ApiError::invalid(format!("{what} must be zero or more.")));
    }
    Ok(Money::from_dollars(v).cents())
}

fn rate(v: Decimal) -> Api<Decimal> {
    if v.is_sign_negative() || v > Decimal::new(6, 1) {
        return Err(ApiError::invalid("The tax rate must be between 0% and 60%."));
    }
    Ok(v)
}

#[derive(Deserialize)]
pub struct NewSettings {
    base_year: i32,
    tfsa: Decimal,
    fhsa_yearly: Decimal,
    fhsa_lifetime: Decimal,
    rrsp: Decimal,
    gross_income: Decimal,
    /// A fraction: 0.30 for 30%.
    marginal_tax_rate: Decimal,
    employer_dcpp: Decimal,
    #[serde(default)]
    province: String,
    pay_periods: Option<i32>,
    #[serde(default)]
    plan_per_pay: Decimal,
    fill_order: Option<String>,
    #[serde(default)]
    annual_bonus: Decimal,
    #[serde(default)]
    refund_to_tfsa: bool,
    /// A fraction: 0.15 for 15% of income.
    #[serde(default)]
    employer_rrsp_pct: Decimal,
    rrsp_reserve: Option<String>,
    #[serde(default)]
    bonus_at_source: bool,
    bonus_to: Option<String>,
    /// The first year of TFSA room, and the year the FHSA was opened. Blank keeps the typed room.
    tfsa_since: Option<i32>,
    fhsa_since: Option<i32>,
    fhsa_last_year: Option<i32>,
    #[serde(default)]
    tfsa_before: Decimal,
    #[serde(default)]
    fhsa_before: Decimal,
}

fn bonus_to(v: Option<String>) -> Api<Option<String>> {
    if v.as_deref().is_some_and(|v| !matches!(v, "RRSP" | "FHSA" | "TFSA" | "ORDER")) {
        return Err(ApiError::invalid("The bonus can go to the RRSP, FHSA, TFSA or through your fill order."));
    }
    Ok(v)
}

fn share(v: Decimal) -> Api<Decimal> {
    if v.is_sign_negative() || v > Decimal::ONE {
        return Err(ApiError::invalid("The employer's share must be between 0% and 100%."));
    }
    Ok(v)
}

pub async fn put_settings(State(st): State<AppState>, user: AuthUser, Json(b): Json<NewSettings>) -> Api<StatusCode> {
    if !(2009..=Utc::now().year()).contains(&b.base_year) {
        return Err(ApiError::invalid("The starting year must be between 2009 and this year."));
    }
    if b.tfsa_since.is_some_and(|y| !(2009..=Utc::now().year()).contains(&y)) || b.fhsa_since.is_some_and(|y| !(2023..=Utc::now().year()).contains(&y)) {
        return Err(ApiError::invalid("TFSA room starts in 2009 at the earliest and the FHSA in 2023, and neither after this year."));
    }
    if b.fhsa_last_year.is_some_and(|last| !(b.fhsa_since.unwrap_or(2023)..=2100).contains(&last)) {
        return Err(ApiError::invalid("The last FHSA year must be on or after the opening year."));
    }
    if !b.province.is_empty() && brackets(&b.province).is_none() {
        return Err(ApiError::invalid("Unknown province."));
    }
    let pay_periods = b.pay_periods.unwrap_or(26);
    if !(1..=52).contains(&pay_periods) {
        return Err(ApiError::invalid("Paycheques a year must be between 1 and 52."));
    }
    let fill_order = b.fill_order.unwrap_or_else(|| "FHSA,RRSP,TFSA".into());
    let mut parts: Vec<&str> = fill_order.split(',').collect();
    parts.sort_unstable();
    if parts != ["FHSA", "RRSP", "TFSA"] {
        return Err(ApiError::invalid("The order must name FHSA, RRSP and TFSA once each."));
    }
    let rrsp_reserve = b.rrsp_reserve.unwrap_or_else(|| "deduct".into());
    if !matches!(rrsp_reserve.as_str(), "deduct" | "next") {
        return Err(ApiError::invalid("Unknown way of keeping RRSP room."));
    }
    sqlx::query(
        "INSERT INTO room_settings (user_id, base_year, tfsa_cents, fhsa_yearly_cents, fhsa_lifetime_cents, rrsp_cents, gross_income_cents, marginal_tax_rate, employer_dcpp_cents, province, pay_periods, plan_per_pay_cents, fill_order, annual_bonus_cents, refund_to_tfsa, employer_rrsp_pct, rrsp_reserve, bonus_at_source, bonus_to, tfsa_since, fhsa_since, tfsa_before_cents, fhsa_before_cents, fhsa_last_year) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24) \
         ON CONFLICT (user_id) DO UPDATE SET base_year = $2, tfsa_cents = $3, fhsa_yearly_cents = $4, fhsa_lifetime_cents = $5, rrsp_cents = $6, gross_income_cents = $7, marginal_tax_rate = $8, employer_dcpp_cents = $9, province = $10, pay_periods = $11, plan_per_pay_cents = $12, fill_order = $13, annual_bonus_cents = $14, refund_to_tfsa = $15, employer_rrsp_pct = $16, rrsp_reserve = $17, bonus_at_source = $18, bonus_to = $19, tfsa_since = $20, fhsa_since = $21, tfsa_before_cents = $22, fhsa_before_cents = $23, fhsa_last_year = $24",
    )
    .bind(user.id)
    .bind(b.base_year)
    .bind(dollars(b.tfsa, "TFSA room")?)
    .bind(dollars(b.fhsa_yearly, "FHSA room")?)
    .bind(dollars(b.fhsa_lifetime, "FHSA lifetime room")?)
    .bind(dollars(b.rrsp, "RRSP room")?)
    .bind(dollars(b.gross_income, "Income")?)
    .bind(rate(b.marginal_tax_rate)?)
    .bind(dollars(b.employer_dcpp, "Pension contributions")?)
    .bind(&b.province)
    .bind(pay_periods)
    .bind(dollars(b.plan_per_pay, "The planned amount")?)
    .bind(&fill_order)
    .bind(dollars(b.annual_bonus, "The bonus")?)
    .bind(b.refund_to_tfsa)
    .bind(share(b.employer_rrsp_pct)?)
    .bind(&rrsp_reserve)
    .bind(b.bonus_at_source)
    .bind(bonus_to(b.bonus_to)?.unwrap_or_else(|| "RRSP".into()))
    .bind(b.tfsa_since)
    .bind(b.fhsa_since)
    .bind(dollars(b.tfsa_before, "Earlier TFSA deposits")?)
    .bind(dollars(b.fhsa_before, "Earlier FHSA deposits")?)
    .bind(b.fhsa_last_year)
    .execute(&st.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct NewOverride {
    gross_income: Option<Decimal>,
    marginal_tax_rate: Option<Decimal>,
    new_tfsa: Option<Decimal>,
    fhsa_limit: Option<Decimal>,
    rrsp_cap: Option<Decimal>,
    employer_dcpp: Option<Decimal>,
    pay_periods: Option<i32>,
    plan_per_pay: Option<Decimal>,
    annual_bonus: Option<Decimal>,
    employer_rrsp_pct: Option<Decimal>,
    bonus_to: Option<String>,
}

/// Replaces one year's overrides. Fields left out go back to the default.
pub async fn put_override(State(st): State<AppState>, user: AuthUser, Path(year): Path<i32>, Json(b): Json<NewOverride>) -> Api<StatusCode> {
    if !(2009..=2100).contains(&year) {
        return Err(ApiError::invalid("Unknown year."));
    }
    if b.pay_periods.is_some_and(|n| !(1..=52).contains(&n)) {
        return Err(ApiError::invalid("Paycheques a year must be between 1 and 52."));
    }
    let opt = |v: Option<Decimal>, what| v.map(|v| dollars(v, what)).transpose();
    sqlx::query(
        "INSERT INTO room_overrides (user_id, year, gross_income_cents, marginal_tax_rate, new_tfsa_cents, fhsa_limit_cents, rrsp_cap_cents, employer_dcpp_cents, pay_periods, plan_per_pay_cents, annual_bonus_cents, employer_rrsp_pct, bonus_to) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) \
         ON CONFLICT (user_id, year) DO UPDATE SET gross_income_cents = $3, marginal_tax_rate = $4, new_tfsa_cents = $5, fhsa_limit_cents = $6, rrsp_cap_cents = $7, employer_dcpp_cents = $8, pay_periods = $9, plan_per_pay_cents = $10, annual_bonus_cents = $11, employer_rrsp_pct = $12, bonus_to = $13",
    )
    .bind(user.id)
    .bind(year)
    .bind(opt(b.gross_income, "Income")?)
    .bind(b.marginal_tax_rate.map(rate).transpose()?)
    .bind(opt(b.new_tfsa, "New TFSA room")?)
    .bind(opt(b.fhsa_limit, "FHSA limit")?)
    .bind(opt(b.rrsp_cap, "RRSP limit")?)
    .bind(opt(b.employer_dcpp, "Pension contributions")?)
    .bind(b.pay_periods)
    .bind(opt(b.plan_per_pay, "The planned amount")?)
    .bind(opt(b.annual_bonus, "The bonus")?)
    .bind(b.employer_rrsp_pct.map(share).transpose()?)
    .bind(bonus_to(b.bonus_to)?)
    .execute(&st.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct EmployerFlag {
    employer: bool,
}

pub async fn set_employer(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<EmployerFlag>) -> Api<StatusCode> {
    let n = sqlx::query("UPDATE transactions SET employer = $1 WHERE id = $2 AND user_id = $3").bind(b.employer).bind(id).bind(user.id).execute(&st.db).await?.rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}


#[derive(Deserialize)]
pub struct Treatment { treatment: String }

pub async fn set_treatment(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<Treatment>) -> Api<StatusCode> {
    if !matches!(b.treatment.as_str(),"cash"|"direct"|"rrsp_to_fhsa"|"review") {
        return Err(ApiError::invalid("Choose the transaction's room treatment."));
    }
    let result = sqlx::query("UPDATE transactions t SET room_treatment=$1, treatment_confirmed=true FROM accounts a
        WHERE t.id=$2 AND t.user_id=$3 AND a.id=t.account_id AND t.kind IN ('DEPOSIT','WITHDRAWAL')
        AND ($1 <> 'rrsp_to_fhsa' OR (a.kind='FHSA' AND t.kind='DEPOSIT'))")
        .bind(b.treatment).bind(id).bind(user.id).execute(&st.db).await?;
    if result.rows_affected()==0 { return Err(ApiError::invalid("Choose a deposit or withdrawal in this account.")); }
    Ok(StatusCode::NO_CONTENT)
}


pub async fn revisions(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<Json<Value>> {
    let rows: Vec<(i64,chrono::DateTime<Utc>)> = sqlx::query_as("SELECT id,saved_at FROM room_plan_revisions WHERE user_id=$1 AND plan_id=$2 ORDER BY id DESC")
        .bind(user.id).bind(id).fetch_all(&st.db).await?;
    Ok(Json(json!(rows)))
}

pub async fn revision(State(st): State<AppState>, user: AuthUser, Path((plan,id)): Path<(i64,i64)>) -> Api<Json<Scenario>> {
    let text: String = sqlx::query_scalar("SELECT plan FROM room_plan_revisions WHERE user_id=$1 AND plan_id=$2 AND id=$3")
        .bind(user.id).bind(plan).bind(id).fetch_optional(&st.db).await?.ok_or_else(ApiError::not_found)?;
    Ok(Json(serde_json::from_str(&text).map_err(|_| ApiError::invalid("Could not read this revision."))?))
}
