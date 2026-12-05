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

use fungram_api::{auth::jwt::issue_access_token, state::AppState};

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

#[tokio::test]
async fn presign_rejects_invalid_mime_and_oversized_file() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    // Invalid MIME type -> 422 VALIDATION_ERROR
    let bad_mime_req = Request::builder()
        .method("POST")
        .uri("/api/v2/media/presign")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "content_type": "application/x-msdownload",
                "size_bytes": 1024
            })
            .to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(bad_mime_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

    // Oversized file (> 50 MB) -> 422 VALIDATION_ERROR
    let oversized_req = Request::builder()
        .method("POST")
        .uri("/api/v2/media/presign")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "content_type": "image/jpeg",
                "size_bytes": 100_000_000
            })
            .to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(oversized_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

    // Zero size -> 422 VALIDATION_ERROR
    let zero_size_req = Request::builder()
        .method("POST")
        .uri("/api/v2/media/presign")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "content_type": "image/jpeg",
                "size_bytes": 0
            })
            .to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(zero_size_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

    // Valid image/jpeg + 1024 -> 200 with upload_url, media_url, key, expires_in_secs == 900
    let valid_req = Request::builder()
        .method("POST")
        .uri("/api/v2/media/presign")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "content_type": "image/jpeg",
                "size_bytes": 1024
            })
            .to_string(),
        ))
        .unwrap();
    let resp = app.oneshot(valid_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = response_json(resp).await;
    assert!(body["upload_url"].as_str().unwrap().starts_with("http://127.0.0.1:9000/fungram-media/"));
    assert!(body["media_url"].as_str().unwrap().starts_with("http://127.0.0.1:9000/fungram-media/"));
    assert!(body["key"].as_str().unwrap().ends_with(".jpg"));
    assert_eq!(body["expires_in_secs"], 900);
}

#[tokio::test]
async fn create_post_rejects_empty_media() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/posts")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "caption": "hello",
                "media": []
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

    // Too many media items (> 10) -> 422 VALIDATION_ERROR
    let too_many_media: Vec<Value> = (0..11)
        .map(|i| {
            json!({
                "media_url": format!("http://127.0.0.1:9000/fungram-media/img_{i}.jpg"),
                "media_type": "image/jpeg"
            })
        })
        .collect();
    let req = Request::builder()
        .method("POST")
        .uri("/api/v2/posts")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "caption": "too many",
                "media": too_many_media
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

#[tokio::test]
async fn feed_home_requires_auth() {
    let app = fungram_api::build_router(offline_state());

    let req = Request::builder()
        .method("GET")
        .uri("/api/v2/feed/home")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");
}

#[tokio::test]
async fn invalid_uuid_path_and_query_return_json_error_envelope() {
    let app = fungram_api::build_router(offline_state());

    // Invalid UUID path -> JSON envelope, not plain text
    let path_req = Request::builder()
        .method("GET")
        .uri("/api/v2/posts/not-a-uuid")
        .body(Body::empty())
        .unwrap();
    let path_resp = app.clone().oneshot(path_req).await.unwrap();
    assert_eq!(path_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let path_body = response_json(path_resp).await;
    assert_eq!(path_body["error"]["code"], "VALIDATION_ERROR");
    assert!(path_body["error"]["message"].is_string());
    assert!(path_body["error"]["details"]["path"].is_array());

    // Invalid query parameter -> JSON envelope
    let query_req = Request::builder()
        .method("GET")
        .uri("/api/v2/feed/explore?limit=notanint")
        .body(Body::empty())
        .unwrap();
    let query_resp = app.oneshot(query_req).await.unwrap();
    assert_eq!(query_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let query_body = response_json(query_resp).await;
    assert_eq!(query_body["error"]["code"], "VALIDATION_ERROR");
    assert!(query_body["error"]["message"].is_string());
    assert!(query_body["error"]["details"]["query"].is_array());
}

#[tokio::test]
async fn create_post_rejects_unsafe_or_invalid_media_urls() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    for bad_url in ["javascript:alert(1)", "not-a-url"] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/v2/posts")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "caption": "hello",
                    "media": [{
                        "media_url": bad_url,
                        "media_type": "image/jpeg"
                    }]
                })
                .to_string(),
            ))
            .unwrap();

        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = response_json(resp).await;
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
        assert!(body["error"]["details"]["media.0.media_url"].is_array());
    }
}

#[tokio::test]
async fn create_post_rejects_negative_and_duplicate_media_positions() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    // Negative position -> 422 VALIDATION_ERROR
    let neg_req = Request::builder()
        .method("POST")
        .uri("/api/v2/posts")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "caption": "hello",
                "media": [{
                    "media_url": "https://cdn.example.com/a.jpg",
                    "media_type": "image/jpeg",
                    "position": -1
                }]
            })
            .to_string(),
        ))
        .unwrap();
    let neg_resp = app.clone().oneshot(neg_req).await.unwrap();
    assert_eq!(neg_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let neg_body = response_json(neg_resp).await;
    assert_eq!(neg_body["error"]["code"], "VALIDATION_ERROR");
    assert!(neg_body["error"]["details"]["media.0.position"].is_array());

    // Duplicate position -> 422 VALIDATION_ERROR
    let dup_req = Request::builder()
        .method("POST")
        .uri("/api/v2/posts")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "caption": "hello",
                "media": [
                    {
                        "media_url": "https://cdn.example.com/a.jpg",
                        "media_type": "image/jpeg",
                        "position": 1
                    },
                    {
                        "media_url": "https://cdn.example.com/b.jpg",
                        "media_type": "image/jpeg",
                        "position": 1
                    }
                ]
            })
            .to_string(),
        ))
        .unwrap();
    let dup_resp = app.oneshot(dup_req).await.unwrap();
    assert_eq!(dup_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let dup_body = response_json(dup_resp).await;
    assert_eq!(dup_body["error"]["code"], "VALIDATION_ERROR");
    assert!(dup_body["error"]["details"]["media.1.position"].is_array());
}

#[tokio::test]
async fn create_feed_and_owner_only_delete() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!(
            "skipping create_feed_and_owner_only_delete: TEST_DATABASE_URL/DATABASE_URL unset"
        );
        return;
    };

    let suffix_a = Uuid::new_v4().simple().to_string();
    let user_a_name = format!("pa_{}", &suffix_a[..10]);
    let suffix_b = Uuid::new_v4().simple().to_string();
    let user_b_name = format!("pb_{}", &suffix_b[..10]);

    // Register User A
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
    let a_token = a_body["access_token"].as_str().unwrap().to_string();

    // Register User B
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

    // User A follows User B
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

    // User B creates a post
    let create_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v2/posts")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "caption": "Sunset over Fungram",
                        "media": [
                            {
                                "media_url": "http://127.0.0.1:9000/fungram-media/sunset_1.jpg",
                                "media_type": "image/jpeg",
                                "width": 1080,
                                "height": 1080,
                                "position": 0
                            },
                            {
                                "media_url": "http://127.0.0.1:9000/fungram-media/sunset_2.jpg",
                                "media_type": "image/jpeg",
                                "width": 1080,
                                "height": 1350,
                                "position": 1
                            }
                        ]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created = response_json(create_resp).await;
    let post_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["user_id"], b_id);
    assert_eq!(created["caption"], "Sunset over Fungram");
    assert_eq!(created["media"].as_array().unwrap().len(), 2);

    // GET /api/v2/posts/{id}
    let get_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v2/posts/{post_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let fetched = response_json(get_resp).await;
    assert_eq!(fetched["id"], post_id);
    assert_eq!(fetched["media"][0]["position"], 0);
    assert_eq!(fetched["media"][1]["position"], 1);

    // User A sees User B's post in GET /api/v2/feed/home
    let home_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v2/feed/home?limit=20")
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(home_resp.status(), StatusCode::OK);
    let home_body = response_json(home_resp).await;
    let home_items = home_body["items"].as_array().unwrap();
    assert!(home_items.iter().any(|p| p["id"] == post_id));

    // Public explore feed also includes the post
    let explore_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v2/feed/explore?limit=20")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(explore_resp.status(), StatusCode::OK);
    let explore_body = response_json(explore_resp).await;
    let explore_items = explore_body["items"].as_array().unwrap();
    assert!(explore_items.iter().any(|p| p["id"] == post_id));

    // User A attempting to delete User B's post -> 403 FORBIDDEN
    let forbidden_del = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v2/posts/{post_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden_del.status(), StatusCode::FORBIDDEN);
    let forbidden_body = response_json(forbidden_del).await;
    assert_eq!(forbidden_body["error"]["code"], "FORBIDDEN");

    // User B deletes own post -> 204 NO CONTENT
    let owner_del = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v2/posts/{post_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(owner_del.status(), StatusCode::NO_CONTENT);

    // Subsequent GET /api/v2/posts/{id} -> 404 NOT FOUND
    let get_after_del = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v2/posts/{post_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_after_del.status(), StatusCode::NOT_FOUND);
    let not_found_body = response_json(get_after_del).await;
    assert_eq!(not_found_body["error"]["code"], "NOT_FOUND");
}
