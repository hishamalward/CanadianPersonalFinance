use std::sync::Arc;

use sqlx::postgres::PgPoolOptions;
use stash_server::{app, AppState, Config};

#[tokio::main]
async fn main() {
    // .env.local is where the Neon CLI writes connection strings; it wins over .env.
    dotenvy::from_filename(".env.local").ok();
    dotenvy::dotenv().ok();
    let cfg = Config::from_env();
    // Prefer Neon's direct URL: migrations take a session lock, which a connection pooler can break.
    let db_url = std::env::var("DATABASE_URL_UNPOOLED")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .expect("DATABASE_URL is required");
    // Small pool: free hosted Postgres allows few connections.
    let db = PgPoolOptions::new().max_connections(5).connect(&db_url).await.expect("cannot reach the database");
    let mut migrations = sqlx::migrate!("../../migrations");
    // Accept only the original v22 fingerprint on databases that already applied its private budget defaults.
    const ORIGINAL: &str = "5d8c6ac4c03169a480723f3603a6289549a41a6808ca5970dfcb7a7deb42468f615ffcb789856b1769c8eaa5184c1c7b";
    const EXAMPLE: &str = "3c51b972747c1c672c1b3ec209836c076d29158ac84b8fa024e3c5cc01c283c8880d84b2fa0b8abe4230a28f7c059520";
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(&db).await.expect("cannot check migration history");
    if exists {
        let applied: Option<String> = sqlx::query_scalar("SELECT encode(checksum, 'hex') FROM _sqlx_migrations WHERE version = 22")
            .fetch_optional(&db).await.expect("cannot check budget migration");
        if applied.as_deref() == Some(ORIGINAL) {
            let budget = migrations.migrations.to_mut().iter_mut().find(|m| m.version == 22).unwrap();
            assert_eq!(hex::encode(&budget.checksum), EXAMPLE, "budget migration changed");
            budget.checksum = hex::decode(ORIGINAL).unwrap().into();
        }
    }
    // Keep this release restartable after the debt upgrade, without applying it on startup.
    let upgrade = std::env::args().nth(1).as_deref() == Some("--upgrade-debts");
    if upgrade || (exists && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM _sqlx_migrations WHERE version=26)")
        .fetch_one(&db).await.expect("cannot check debt migration")) {
        let next = sqlx::migrate!("./upgrade");
        migrations.migrations.to_mut().extend(next.iter().cloned());
    }
    migrations.run(&db).await.expect("migrations failed");

    if upgrade { return; }
    let port = std::env::var("PORT").unwrap_or_else(|_| "5060".into());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await.expect("cannot bind port");
    println!("maple-stash listening on :{port} (google sign-in: {})", if cfg.google.is_some() { "on" } else { "off" });
    // Yahoo turns away clients without a browser-like User-Agent; the timeout keeps a stuck call from hanging a sync.
    let http = reqwest::Client::builder().user_agent("Mozilla/5.0 (compatible; maple-stash)").timeout(std::time::Duration::from_secs(30)).build().expect("http client");
    let state = AppState { db, cfg: Arc::new(cfg), http };
    axum::serve(listener, app(state)).await.expect("server error");
}
