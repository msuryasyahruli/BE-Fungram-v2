use std::sync::Arc;

use axum::Router;
use sqlx::postgres::PgPoolOptions;

use fungram_api::{build_router, config::Config, state::AppState};

#[allow(dead_code)]
pub struct TestApp {
    pub router: Router,
    pub state: AppState,
}

#[allow(dead_code)]
pub fn test_database_url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .ok()
        .filter(|url| !url.trim().is_empty())
}

#[allow(dead_code)]
pub fn test_redis_url() -> Option<String> {
    std::env::var("TEST_REDIS_URL")
        .or_else(|_| std::env::var("REDIS_URL"))
        .ok()
        .filter(|url| !url.trim().is_empty())
}

#[allow(dead_code)]
pub fn test_config(database_url: String) -> Config {
    Config {
        host: "127.0.0.1".to_string(),
        port: 0,
        database_url,
        redis_url: std::env::var("TEST_REDIS_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1/".to_string()),
        jwt_secret: "test-secret-key".to_string(),
        jwt_access_ttl_secs: 900,
        jwt_refresh_ttl_secs: 604800,
        s3_endpoint: "http://127.0.0.1:9000".to_string(),
        s3_bucket: "fungram-media".to_string(),
        s3_region: "us-east-1".to_string(),
        s3_access_key: "minioadmin".to_string(),
        s3_secret_key: "minioadmin".to_string(),
        rate_limit_max_requests: 60,
        rate_limit_window_secs: 60,
        trust_proxy_headers: false,
    }
}

#[allow(dead_code)]
pub fn test_s3_client(config: &Config) -> aws_sdk_s3::Client {
    let credentials = aws_sdk_s3::config::Credentials::new(
        &config.s3_access_key,
        &config.s3_secret_key,
        None,
        None,
        "test",
    );
    let s3_config = aws_sdk_s3::Config::builder()
        .behavior_version_latest()
        .region(aws_sdk_s3::config::Region::new(config.s3_region.clone()))
        .endpoint_url(&config.s3_endpoint)
        .credentials_provider(credentials)
        .force_path_style(true)
        .build();
    aws_sdk_s3::Client::from_conf(s3_config)
}

#[allow(dead_code)]
pub async fn spawn_test_app_with_url(database_url: String) -> TestApp {
    let config = Arc::new(test_config(database_url));
    let db = PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.database_url)
        .await
        .expect("failed to connect to test Postgres database");

    sqlx::migrate!("./migrations")
        .run(&db)
        .await
        .expect("failed to run migrations");

    let redis = redis::Client::open(config.redis_url.as_str())
        .expect("failed to create test Redis client");
    let s3 = test_s3_client(&config);

    let state = AppState::new(db, redis, s3, config);

    let router = build_router(state.clone());

    TestApp { router, state }
}

#[allow(dead_code)]
pub async fn spawn_test_app() -> Option<TestApp> {
    let database_url = test_database_url()?;
    Some(spawn_test_app_with_url(database_url).await)
}
