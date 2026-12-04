use std::sync::Arc;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

use fungram_api::{build_router, config::Config, state::AppState};

fn test_config() -> Config {
    Config {
        host: "127.0.0.1".to_string(),
        port: 8080,
        database_url: "postgres://localhost/test".to_string(),
        redis_url: "redis://127.0.0.1/".to_string(),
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

fn test_s3_client() -> aws_sdk_s3::Client {
    let s3_config = aws_sdk_s3::Config::builder()
        .behavior_version_latest()
        .region(aws_sdk_s3::config::Region::new("us-east-1"))
        .build();
    aws_sdk_s3::Client::from_conf(s3_config)
}

#[tokio::test]
async fn health_returns_ok_and_json() {
    let db = PgPoolOptions::new()
        .connect_lazy("postgres://localhost/test")
        .expect("lazy pg pool");
    let redis = redis::Client::open("redis://127.0.0.1/").expect("redis client");
    let s3 = test_s3_client();
    let config = Arc::new(test_config());

    let state = AppState::new(db, redis, s3, config);

    let app = build_router(state);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(json, serde_json::json!({ "status": "ok" }));
}

#[tokio::test]
async fn unknown_route_returns_json_not_found() {
    let db = PgPoolOptions::new()
        .connect_lazy("postgres://localhost/test")
        .expect("lazy pg pool");
    let redis = redis::Client::open("redis://127.0.0.1/").expect("redis client");
    let s3 = test_s3_client();
    let config = Arc::new(test_config());

    let state = AppState::new(db, redis, s3, config);

    let app = build_router(state);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(json["error"]["code"], "NOT_FOUND");
    assert!(json["error"]["message"].is_string());
    assert_eq!(json["error"]["details"], serde_json::json!({}));
}
