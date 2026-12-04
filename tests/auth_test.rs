mod common;

use std::sync::Arc;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    routing::get,
    Json, Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use fungram_api::{
    auth::{
        jwt::{issue_access_token, verify_access_token, AuthUser},
        password::{hash_password, verify_password},
    },
    error::AppError,
    state::AppState,
};

fn offline_state() -> AppState {
    let config = Arc::new(common::test_config("postgres://localhost/test".to_string()));
    let db = PgPoolOptions::new()
        .connect_lazy(&config.database_url)
        .expect("lazy pg pool");
    let redis = redis::Client::open(config.redis_url.as_str()).expect("redis client");
    let s3 = common::test_s3_client(&config);

    AppState::new(db, redis, s3, config)
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn password_hash_and_verify_roundtrip() {
    let password = "correct-horse-battery-staple";
    let hash = hash_password(password).expect("hashing should succeed");
    assert_ne!(hash, password);
    assert!(hash.starts_with("$argon2"));

    assert!(
        verify_password(password, &hash).expect("verify should succeed"),
        "correct password must verify"
    );
    assert!(
        !verify_password("wrong-password", &hash).expect("verify should succeed"),
        "wrong password must not verify"
    );
}

#[test]
fn jwt_issue_and_verify_and_reject_invalid_or_expired() {
    let user_id = Uuid::new_v4();
    let secret = "super-secret-jwt-key";

    let token = issue_access_token(user_id, secret, 900).expect("issue token");
    let verified_id = verify_access_token(&token, secret).expect("verify token");
    assert_eq!(verified_id, user_id);

    // Tampered token (wrong signature / modified payload)
    let tampered = format!("{token}x");
    assert!(matches!(
        verify_access_token(&tampered, secret),
        Err(AppError::Unauthorized)
    ));

    // Wrong secret
    assert!(matches!(
        verify_access_token(&token, "different-secret"),
        Err(AppError::Unauthorized)
    ));

    // Expired token
    let expired = issue_access_token(user_id, secret, -120).expect("issue expired token");
    assert!(matches!(
        verify_access_token(&expired, secret),
        Err(AppError::Unauthorized)
    ));
}

#[tokio::test]
async fn auth_user_extractor_rejects_missing_or_invalid_bearer() {
    async fn protected(auth: AuthUser) -> Json<Value> {
        Json(json!({ "user_id": auth.user_id }))
    }

    let state = offline_state();
    let secret = state.config.jwt_secret.clone();
    let app = Router::new()
        .route("/protected", get(protected))
        .with_state(state);

    // Missing Authorization header
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/protected")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");

    // Non-Bearer scheme
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/protected")
                .header(header::AUTHORIZATION, "Basic dXNlcjpwYXNz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");

    // Invalid Bearer token
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/protected")
                .header(header::AUTHORIZATION, "Bearer not.a.valid.jwt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");

    // Valid Bearer token succeeds and extracts user_id
    let user_id = Uuid::new_v4();
    let valid_token = issue_access_token(user_id, &secret, 900).unwrap();
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/protected")
                .header(header::AUTHORIZATION, format!("Bearer {valid_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = response_json(resp).await;
    assert_eq!(body["user_id"], user_id.to_string());
}

#[tokio::test]
async fn register_rejects_invalid_input_with_422() {
    let app = fungram_api::build_router(offline_state());

    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": "ab",
                "email": "not-an-email",
                "password": "short"
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(body["error"]["details"]["username"].is_array());
    assert!(body["error"]["details"]["email"].is_array());
    assert!(body["error"]["details"]["password"].is_array());
}

#[tokio::test]
async fn login_rejects_malformed_json_with_json_envelope() {
    let app = fungram_api::build_router(offline_state());

    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{bad"))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(body["error"]["message"].is_string());
    assert!(body["error"]["details"]["body"].is_array());
}

#[tokio::test]
async fn register_and_login_reject_oversized_password_and_invalid_usernames() {
    let app = fungram_api::build_router(offline_state());
    let oversized_password = "p".repeat(129);

    // Register with >128-char password -> 422 VALIDATION_ERROR
    let reg_pw_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": "valid_user",
                "email": "valid@example.com",
                "password": oversized_password
            })
            .to_string(),
        ))
        .unwrap();
    let reg_pw_resp = app.clone().oneshot(reg_pw_req).await.unwrap();
    assert_eq!(reg_pw_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let reg_pw_body = response_json(reg_pw_resp).await;
    assert_eq!(reg_pw_body["error"]["code"], "VALIDATION_ERROR");
    assert!(reg_pw_body["error"]["details"]["password"].is_array());

    // Login with >128-char password -> 422 VALIDATION_ERROR
    let login_pw_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "email_or_username": "valid@example.com",
                "password": oversized_password
            })
            .to_string(),
        ))
        .unwrap();
    let login_pw_resp = app.clone().oneshot(login_pw_req).await.unwrap();
    assert_eq!(login_pw_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let login_pw_body = response_json(login_pw_resp).await;
    assert_eq!(login_pw_body["error"]["code"], "VALIDATION_ERROR");
    assert!(login_pw_body["error"]["details"]["password"].is_array());

    // Reserved username "search" and "SEARCH" -> 422 VALIDATION_ERROR
    for reserved in ["search", "SEARCH", "Me"] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/v2/auth/register")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "username": reserved,
                    "email": "valid@example.com",
                    "password": "password123"
                })
                .to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = response_json(resp).await;
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
        assert!(body["error"]["details"]["username"].is_array());
    }

    // Disallowed character username "user@evil" -> 422 VALIDATION_ERROR
    let bad_user_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": "user@evil",
                "email": "valid@example.com",
                "password": "password123"
            })
            .to_string(),
        ))
        .unwrap();
    let bad_user_resp = app.clone().oneshot(bad_user_req).await.unwrap();
    assert_eq!(bad_user_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bad_user_body = response_json(bad_user_resp).await;
    assert_eq!(bad_user_body["error"]["code"], "VALIDATION_ERROR");
    assert!(bad_user_body["error"]["details"]["username"].is_array());

    // Oversized display_name (>100 chars after trim) -> 422 VALIDATION_ERROR
    let bad_dn_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": "good_user_1",
                "email": "valid@example.com",
                "password": "password123",
                "display_name": "d".repeat(101)
            })
            .to_string(),
        ))
        .unwrap();
    let bad_dn_resp = app.oneshot(bad_dn_req).await.unwrap();
    assert_eq!(bad_dn_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bad_dn_body = response_json(bad_dn_resp).await;
    assert_eq!(bad_dn_body["error"]["code"], "VALIDATION_ERROR");
    assert!(bad_dn_body["error"]["details"]["display_name"].is_array());
}

#[tokio::test]
async fn register_and_login_returns_tokens() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!("skipping register_and_login_returns_tokens: TEST_DATABASE_URL/DATABASE_URL unset");
        return;
    };

    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("user_{}", &suffix[..12]);
    let email = format!("{username}@example.com");
    let password = "password1234";

    let register_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": username,
                "email": email,
                "password": password,
                "display_name": "Test User"
            })
            .to_string(),
        ))
        .unwrap();

    let reg_resp = app.router.clone().oneshot(register_req).await.unwrap();
    assert_eq!(reg_resp.status(), StatusCode::CREATED);
    let reg_body = response_json(reg_resp).await;
    assert_eq!(reg_body["user"]["username"], username);
    assert_eq!(reg_body["user"]["email"], email);
    assert!(reg_body["access_token"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(reg_body["refresh_token"].as_str().is_some_and(|s| !s.is_empty()));

    let login_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "email_or_username": email,
                "password": password
            })
            .to_string(),
        ))
        .unwrap();

    let login_resp = app.router.clone().oneshot(login_req).await.unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let login_body = response_json(login_resp).await;
    assert_eq!(login_body["user"]["username"], username);
    assert!(login_body["access_token"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(login_body["refresh_token"].as_str().is_some_and(|s| !s.is_empty()));
}

#[tokio::test]
async fn refresh_with_revoked_token_returns_401() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!("skipping refresh_with_revoked_token_returns_401: TEST_DATABASE_URL/DATABASE_URL unset");
        return;
    };

    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("user_{}", &suffix[..12]);
    let email = format!("{username}@example.com");
    let password = "password1234";

    let register_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": username,
                "email": email,
                "password": password
            })
            .to_string(),
        ))
        .unwrap();

    let reg_resp = app.router.clone().oneshot(register_req).await.unwrap();
    assert_eq!(reg_resp.status(), StatusCode::CREATED);
    let reg_body = response_json(reg_resp).await;
    let refresh_token = reg_body["refresh_token"].as_str().unwrap().to_string();

    // Logout to revoke refresh token
    let logout_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/logout")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "refresh_token": refresh_token }).to_string()))
        .unwrap();

    let logout_resp = app.router.clone().oneshot(logout_req).await.unwrap();
    assert_eq!(logout_resp.status(), StatusCode::NO_CONTENT);

    // Attempting to refresh with the revoked token must return 401 UNAUTHORIZED
    let refresh_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/refresh")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "refresh_token": refresh_token }).to_string()))
        .unwrap();

    let refresh_resp = app.router.clone().oneshot(refresh_req).await.unwrap();
    assert_eq!(refresh_resp.status(), StatusCode::UNAUTHORIZED);
    let refresh_body = response_json(refresh_resp).await;
    assert_eq!(refresh_body["error"]["code"], "UNAUTHORIZED");
}
