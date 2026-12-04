mod common;

use std::{
    net::{Ipv6Addr, SocketAddr},
    sync::Arc,
};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use fungram_api::{build_router, state::AppState};

fn offline_state_with_rate_limit(
    max_requests: u64,
    window_secs: u64,
    trust_proxy_headers: bool,
) -> AppState {
    let mut config = common::test_config("postgres://localhost/test".to_string());
    config.rate_limit_max_requests = max_requests;
    config.rate_limit_window_secs = window_secs;
    config.trust_proxy_headers = trust_proxy_headers;
    let config = Arc::new(config);

    let db = PgPoolOptions::new()
        .connect_lazy(&config.database_url)
        .expect("lazy pg pool");
    let redis = redis::Client::open(config.redis_url.as_str()).expect("redis client");
    let s3 = common::test_s3_client(&config);

    AppState::new(db, redis, s3, config)
}

fn unique_socket_addr() -> SocketAddr {
    SocketAddr::from((Ipv6Addr::from(Uuid::new_v4().as_u128()), 40000))
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn auth_login_returns_429_after_limit_exceeded() {
    let state = offline_state_with_rate_limit(3, 60, false);
    let app = build_router(state);
    let peer_addr = unique_socket_addr();

    for i in 0..3 {
        let req = Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ConnectInfo(peer_addr))
            .body(Body::from("{}"))
            .unwrap();

        let response = app.clone().oneshot(req).await.unwrap();
        assert_ne!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "request {} should not be rate limited",
            i + 1
        );
    }

    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .extension(ConnectInfo(peer_addr))
        .body(Body::from("{}"))
        .unwrap();

    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);

    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .expect("Retry-After header must be present")
        .to_str()
        .unwrap()
        .parse::<u64>()
        .expect("Retry-After must be a valid u64");
    assert!(retry_after >= 1 && retry_after <= 60);

    let body = response_json(response).await;
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    assert!(body["error"]["message"].is_string());
    assert!(body["error"]["details"]["retry_after_secs"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn media_presign_returns_429_after_limit_exceeded() {
    let state = offline_state_with_rate_limit(2, 60, false);
    let app = build_router(state);
    let peer_addr = unique_socket_addr();

    for i in 0..2 {
        let req = Request::builder()
            .method("POST")
            .uri("/api/v2/media/presign")
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ConnectInfo(peer_addr))
            .body(Body::from("{}"))
            .unwrap();

        let response = app.clone().oneshot(req).await.unwrap();
        assert_ne!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "request {} should not be rate limited",
            i + 1
        );
    }

    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/media/presign")
        .header(header::CONTENT_TYPE, "application/json")
        .extension(ConnectInfo(peer_addr))
        .body(Body::from("{}"))
        .unwrap();

    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().get(header::RETRY_AFTER).is_some());

    let body = response_json(response).await;
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    assert!(body["error"]["details"]["retry_after_secs"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn untrusted_proxy_headers_cannot_bypass_rate_limit() {
    let state = offline_state_with_rate_limit(2, 60, false);
    let app = build_router(state);
    let peer_addr = unique_socket_addr();

    for i in 0..2 {
        let spoofed_ip = format!("spoofed-{}-{}", i, Uuid::new_v4());
        let req = Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", &spoofed_ip)
            .header("x-real-ip", &spoofed_ip)
            .extension(ConnectInfo(peer_addr))
            .body(Body::from("{}"))
            .unwrap();

        let response = app.clone().oneshot(req).await.unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    let rotated_ip = format!("spoofed-bypass-{}", Uuid::new_v4());
    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", &rotated_ip)
        .header("x-real-ip", &rotated_ip)
        .extension(ConnectInfo(peer_addr))
        .body(Body::from("{}"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = response_json(response).await;
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
}

#[tokio::test]
async fn trusted_proxy_headers_isolate_unique_forwarded_ips() {
    let state = offline_state_with_rate_limit(2, 60, true);
    let app = build_router(state);
    let shared_proxy_addr = unique_socket_addr();
    let client_ip_a = format!("forwarded-a-{}", Uuid::new_v4());
    let client_ip_b = format!("forwarded-b-{}", Uuid::new_v4());

    for _ in 0..2 {
        let req = Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", format!("{client_ip_a}, 10.0.0.1"))
            .extension(ConnectInfo(shared_proxy_addr))
            .body(Body::from("{}"))
            .unwrap();

        let response = app.clone().oneshot(req).await.unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    // 3rd request for client A is rate limited
    let limited_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", &client_ip_a)
        .extension(ConnectInfo(shared_proxy_addr))
        .body(Body::from("{}"))
        .unwrap();

    let limited_resp = app.clone().oneshot(limited_req).await.unwrap();
    assert_eq!(limited_resp.status(), StatusCode::TOO_MANY_REQUESTS);

    // Client B behind the same proxy is unaffected
    let other_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", &client_ip_b)
        .extension(ConnectInfo(shared_proxy_addr))
        .body(Body::from("{}"))
        .unwrap();

    let other_resp = app.oneshot(other_req).await.unwrap();
    assert_ne!(other_resp.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn health_endpoint_is_not_rate_limited() {
    let state = offline_state_with_rate_limit(2, 60, false);
    let app = build_router(state);
    let peer_addr = unique_socket_addr();

    for _ in 0..4 {
        let req = Request::builder()
            .method("GET")
            .uri("/health")
            .extension(ConnectInfo(peer_addr))
            .body(Body::empty())
            .unwrap();

        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}
