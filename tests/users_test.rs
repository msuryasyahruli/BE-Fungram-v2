mod common;

use std::sync::Arc;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use fungram_api::{
    auth::jwt::issue_access_token,
    error::AppError,
    state::AppState,
    users::{decode_cursor, encode_cursor, escape_like_pattern, UpdateProfileRequest},
    validation::validate_request,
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
fn escape_like_pattern_escapes_wildcards_and_backslash() {
    assert_eq!(escape_like_pattern("alice"), "alice");
    assert_eq!(escape_like_pattern("%"), r"\%");
    assert_eq!(escape_like_pattern("_"), r"\_");
    assert_eq!(escape_like_pattern(r"\"), r"\\");
    assert_eq!(escape_like_pattern(r"a%b_c\d"), r"a\%b\_c\\d");
}

#[test]
fn cursor_encode_decode_roundtrip_is_url_safe() {
    let ts = chrono::DateTime::parse_from_rfc3339("2026-12-02T15:45:30.123456Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let id = Uuid::new_v4();

    let encoded = encode_cursor(ts, id);
    assert!(
        !encoded.contains('+'),
        "encoded cursor must not contain '+': {encoded}"
    );
    let (ts_part, id_part) = encoded.split_once('|').expect("cursor delimiter");
    assert!(
        ts_part.ends_with('Z'),
        "cursor timestamp must end with 'Z': {ts_part}"
    );
    assert_eq!(id_part, id.to_string());

    let (decoded_ts, decoded_id) = decode_cursor(&encoded).expect("cursor decode");
    assert_eq!(decoded_ts, ts);
    assert_eq!(decoded_id, id);

    assert!(matches!(
        decode_cursor("invalid-cursor"),
        Err(AppError::Validation(_))
    ));
}

#[tokio::test]
async fn self_follow_returns_validation_error() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v2/users/{user_id}/follow"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

#[tokio::test]
async fn unauthenticated_users_me_returns_401() {
    let app = fungram_api::build_router(offline_state());

    let req = Request::builder()
        .method("GET")
        .uri("/api/v2/users/me")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");
}

#[tokio::test]
async fn update_profile_rejects_invalid_payload() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    let long_bio = "a".repeat(501);
    let req = Request::builder()
        .method("PATCH")
        .uri("/api/v2/users/me")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "bio": long_bio }).to_string()))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(body["error"]["details"]["bio"].is_array());
}

#[tokio::test]
async fn update_profile_rejects_unsafe_or_invalid_avatar_url() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    for bad_url in ["javascript:alert(1)", "not-a-url"] {
        let req = Request::builder()
            .method("PATCH")
            .uri("/api/v2/users/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "avatar_url": bad_url }).to_string()))
            .unwrap();

        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = response_json(resp).await;
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
        assert!(body["error"]["details"]["avatar_url"].is_array());
    }
}

#[test]
fn update_profile_request_distinguishes_omitted_vs_null_avatar_url() {
    let omitted: UpdateProfileRequest = serde_json::from_value(json!({})).unwrap();
    assert_eq!(omitted.avatar_url, None);
    assert!(validate_request(&omitted).is_ok());

    let cleared: UpdateProfileRequest = serde_json::from_value(json!({ "avatar_url": null })).unwrap();
    assert_eq!(cleared.avatar_url, Some(None));
    assert!(validate_request(&cleared).is_ok());

    let set_url: UpdateProfileRequest = serde_json::from_value(json!({
        "avatar_url": "https://cdn.example.com/avatar.png"
    }))
    .unwrap();
    assert_eq!(
        set_url.avatar_url,
        Some(Some("https://cdn.example.com/avatar.png".to_string()))
    );
    assert!(validate_request(&set_url).is_ok());
}

#[tokio::test]
async fn cors_preflight_returns_allow_origin_and_methods() {
    let app = fungram_api::build_router(offline_state());

    let req = Request::builder()
        .method("OPTIONS")
        .uri("/api/v2/users/me")
        .header(header::ORIGIN, "http://localhost:3000")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "PATCH")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp
        .headers()
        .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    assert!(resp
        .headers()
        .contains_key(header::ACCESS_CONTROL_ALLOW_METHODS));
}

#[tokio::test]
async fn profile_update_and_search() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!("skipping profile_update_and_search: TEST_DATABASE_URL/DATABASE_URL unset");
        return;
    };

    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("prof_{}", &suffix[..10]);
    let email = format!("{username}@example.com");

    // Register user
    let reg_req = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "username": username,
                "email": email,
                "password": "password1234",
                "display_name": "Initial Name"
            })
            .to_string(),
        ))
        .unwrap();
    let reg_resp = app.router.clone().oneshot(reg_req).await.unwrap();
    assert_eq!(reg_resp.status(), StatusCode::CREATED);
    let reg_body = response_json(reg_resp).await;
    let token = reg_body["access_token"].as_str().unwrap().to_string();

    // Update profile via PATCH /api/v2/users/me
    let patch_req = Request::builder()
        .method("PATCH")
        .uri("/api/v2/users/me")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "display_name": "Updated Name",
                "bio": "Hello from Fungram!"
            })
            .to_string(),
        ))
        .unwrap();
    let patch_resp = app.router.clone().oneshot(patch_req).await.unwrap();
    assert_eq!(patch_resp.status(), StatusCode::OK);
    let patch_body = response_json(patch_resp).await;
    assert_eq!(patch_body["display_name"], "Updated Name");
    assert_eq!(patch_body["bio"], "Hello from Fungram!");
    assert_eq!(patch_body["followers_count"], 0);
    assert_eq!(patch_body["following_count"], 0);
    assert_eq!(patch_body["posts_count"], 0);

    // Fetch via GET /api/v2/users/{username}
    let get_req = Request::builder()
        .method("GET")
        .uri(format!("/api/v2/users/{username}"))
        .body(Body::empty())
        .unwrap();
    let get_resp = app.router.clone().oneshot(get_req).await.unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let get_body = response_json(get_resp).await;
    assert_eq!(get_body["username"], username);
    assert_eq!(get_body["display_name"], "Updated Name");
    assert_eq!(get_body["bio"], "Hello from Fungram!");

    // Search via GET /api/v2/users/search?q=...
    let search_req = Request::builder()
        .method("GET")
        .uri(format!("/api/v2/users/search?q={username}&limit=10"))
        .body(Body::empty())
        .unwrap();
    let search_resp = app.router.clone().oneshot(search_req).await.unwrap();
    assert_eq!(search_resp.status(), StatusCode::OK);
    let search_body = response_json(search_resp).await;
    let items = search_body["items"].as_array().unwrap();
    assert!(items.iter().any(|u| u["username"] == username));
}

#[tokio::test]
async fn follow_unfollow_and_self_follow_rejected() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!(
            "skipping follow_unfollow_and_self_follow_rejected: TEST_DATABASE_URL/DATABASE_URL unset"
        );
        return;
    };

    let suffix_a = Uuid::new_v4().simple().to_string();
    let user_a_name = format!("fa_{}", &suffix_a[..10]);
    let suffix_b = Uuid::new_v4().simple().to_string();
    let user_b_name = format!("fb_{}", &suffix_b[..10]);

    // Register user A
    let reg_a = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v2/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "username": user_a_name,
                        "email": format!("{user_a_name}@example.com"),
                        "password": "password1234"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_a.status(), StatusCode::CREATED);
    let a_body = response_json(reg_a).await;
    let a_id = a_body["user"]["id"].as_str().unwrap().to_string();
    let a_token = a_body["access_token"].as_str().unwrap().to_string();

    // Register user B
    let reg_b = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v2/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "username": user_b_name,
                        "email": format!("{user_b_name}@example.com"),
                        "password": "password1234"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_b.status(), StatusCode::CREATED);
    let b_body = response_json(reg_b).await;
    let b_id = b_body["user"]["id"].as_str().unwrap().to_string();
    let b_token = b_body["access_token"].as_str().unwrap().to_string();

    // Self-follow rejected
    let self_follow = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v2/users/{a_id}/follow"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(self_follow.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // User A follows User B -> 204
    let follow_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v2/users/{b_id}/follow"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(follow_resp.status(), StatusCode::NO_CONTENT);

    // Duplicate follow is idempotent -> 204
    let dup_follow_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v2/users/{b_id}/follow"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dup_follow_resp.status(), StatusCode::NO_CONTENT);

    // Verify User B received exactly 1 "follow" notification
    let notif_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v2/notifications?limit=20")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(notif_resp.status(), StatusCode::OK);
    let notif_page = response_json(notif_resp).await;
    let notif_items = notif_page["items"].as_array().unwrap();
    let follow_notifs: Vec<&Value> = notif_items
        .iter()
        .filter(|n| n["kind"] == "follow" && n["actor_id"] == a_id)
        .collect();
    assert_eq!(follow_notifs.len(), 1);
    assert!(follow_notifs[0]["target_id"].is_null());

    // Verify User B follower count == 1
    let b_profile_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v2/users/{user_b_name}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(b_profile_resp.status(), StatusCode::OK);
    let b_profile = response_json(b_profile_resp).await;
    assert_eq!(b_profile["followers_count"], 1);

    // Verify followers list contains User A
    let followers_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v2/users/{b_id}/followers"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(followers_resp.status(), StatusCode::OK);
    let followers_body = response_json(followers_resp).await;
    let followers = followers_body["items"].as_array().unwrap();
    assert_eq!(followers.len(), 1);
    assert_eq!(followers[0]["id"], a_id);

    // Verify following list of User A contains User B
    let following_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v2/users/{a_id}/following"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(following_resp.status(), StatusCode::OK);
    let following_body = response_json(following_resp).await;
    let following = following_body["items"].as_array().unwrap();
    assert_eq!(following.len(), 1);
    assert_eq!(following[0]["id"], b_id);

    // Unfollow -> 204
    let unfollow_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v2/users/{b_id}/follow"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unfollow_resp.status(), StatusCode::NO_CONTENT);

    // Verify User B follower count == 0
    let b_profile_after = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v2/users/{user_b_name}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(b_profile_after.status(), StatusCode::OK);
    let b_profile_after_body = response_json(b_profile_after).await;
    assert_eq!(b_profile_after_body["followers_count"], 0);
}
