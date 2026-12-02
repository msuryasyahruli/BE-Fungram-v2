mod common;

use std::sync::Arc;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use fungram_api::{
    auth::jwt::issue_access_token,
    notifications::{
        repo::{build_notification_event, user_events_channel},
        NotificationResponse,
    },
    state::AppState,
};

fn offline_state() -> AppState {
    let config = Arc::new(common::test_config("postgres://localhost/test".to_string()));
    let db = PgPoolOptions::new()
        .connect_lazy(&config.database_url)
        .expect("lazy pg pool");
    let redis = redis::Client::open(config.redis_url.as_str()).expect("redis client");
    let s3 = common::test_s3_client(&config);

    AppState {
        db,
        redis,
        s3,
        config,
    }
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn create_comment_rejects_empty_or_whitespace_body() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let post_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    for bad_body in ["", "   ", "\n\t  "] {
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/posts/{post_id}/comments"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "body": bad_body }).to_string()))
            .unwrap();

        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = response_json(resp).await;
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    }

    // Over 2000 chars -> 422 VALIDATION_ERROR
    let oversized = "a".repeat(2001);
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/posts/{post_id}/comments"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "body": oversized }).to_string()))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

#[tokio::test]
async fn notifications_require_auth() {
    let app = fungram_api::build_router(offline_state());

    let req = Request::builder()
        .method("GET")
        .uri("/api/v1/notifications")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");
}

#[tokio::test]
async fn like_post_requires_auth() {
    let app = fungram_api::build_router(offline_state());
    let post_id = Uuid::new_v4();

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/posts/{post_id}/like"))
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");
}

#[test]
fn notification_channel_and_event_format() {
    let recipient_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let target_id = Uuid::new_v4();
    let notif_id = Uuid::new_v4();

    assert_eq!(
        user_events_channel(recipient_id),
        format!("user:{recipient_id}:events")
    );

    let notification = NotificationResponse {
        id: notif_id,
        recipient_id,
        actor_id,
        kind: "like".to_string(),
        target_id: Some(target_id),
        read_at: None,
        created_at: Utc::now(),
    };

    let event = build_notification_event(notification);
    let serialized = serde_json::to_value(&event).unwrap();
    assert_eq!(serialized["event"], "notification.new");
    assert_eq!(serialized["data"]["id"], notif_id.to_string());
    assert_eq!(serialized["data"]["recipient_id"], recipient_id.to_string());
    assert_eq!(serialized["data"]["actor_id"], actor_id.to_string());
    assert_eq!(serialized["data"]["kind"], "like");
    assert_eq!(serialized["data"]["target_id"], target_id.to_string());
}

#[tokio::test]
async fn like_unlike_and_comment_lifecycle() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!(
            "skipping like_unlike_and_comment_lifecycle: TEST_DATABASE_URL/DATABASE_URL unset"
        );
        return;
    };

    let suffix_a = Uuid::new_v4().simple().to_string();
    let user_a_name = format!("ia_{}", &suffix_a[..10]);
    let suffix_b = Uuid::new_v4().simple().to_string();
    let user_b_name = format!("ib_{}", &suffix_b[..10]);

    // Register User A
    let reg_a = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/register")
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

    // Register User B
    let reg_b = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/register")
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
    let b_token = b_body["access_token"].as_str().unwrap().to_string();

    // User B creates a post
    let post_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/posts")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "caption": "Like and comment me",
                        "media": [{
                            "media_url": "http://127.0.0.1:9000/fungram-media/pic.jpg",
                            "media_type": "image/jpeg"
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_resp.status(), StatusCode::CREATED);
    let post_body = response_json(post_resp).await;
    let post_id = post_body["id"].as_str().unwrap().to_string();

    // User A likes User B's post (twice -> idempotent, only 1 notification)
    for _ in 0..2 {
        let like_resp = app
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/posts/{post_id}/like"))
                    .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(like_resp.status(), StatusCode::NO_CONTENT);
    }

    // User A comments on User B's post
    let comment_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/posts/{post_id}/comments"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "body": "Great shot!" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(comment_resp.status(), StatusCode::CREATED);
    let comment_body = response_json(comment_resp).await;
    assert_eq!(comment_body["body"], "Great shot!");
    assert_eq!(comment_body["post_id"], post_id);
    assert_eq!(comment_body["user_id"], a_id);

    // List comments on post
    let list_comments = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v1/posts/{post_id}/comments?limit=10"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_comments.status(), StatusCode::OK);
    let comments_page = response_json(list_comments).await;
    let comment_items = comments_page["items"].as_array().unwrap();
    assert_eq!(comment_items.len(), 1);
    assert_eq!(comment_items[0]["body"], "Great shot!");

    // User A unlikes User B's post
    let unlike_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/posts/{post_id}/like"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unlike_resp.status(), StatusCode::NO_CONTENT);

    // User B lists notifications and sees both "like" and "comment"
    let notif_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/notifications?limit=20")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(notif_resp.status(), StatusCode::OK);
    let notif_page = response_json(notif_resp).await;
    let items = notif_page["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().any(|n| n["kind"] == "like" && n["actor_id"] == a_id));
    assert!(items.iter().any(|n| n["kind"] == "comment" && n["actor_id"] == a_id));
    assert!(items.iter().all(|n| n["read_at"].is_null()));

    // Mark all notifications read
    let read_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/v1/notifications/read")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read_resp.status(), StatusCode::NO_CONTENT);

    // Verify all notifications are now marked read
    let notif_after = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/notifications?limit=20")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(notif_after.status(), StatusCode::OK);
    let notif_after_page = response_json(notif_after).await;
    let items_after = notif_after_page["items"].as_array().unwrap();
    assert!(items_after.iter().all(|n| !n["read_at"].is_null()));
}

#[tokio::test]
async fn delete_comment_forbidden_for_non_owner() {
    let Some(app) = common::spawn_test_app().await else {
        eprintln!(
            "skipping delete_comment_forbidden_for_non_owner: TEST_DATABASE_URL/DATABASE_URL unset"
        );
        return;
    };

    let suffix_a = Uuid::new_v4().simple().to_string();
    let user_a_name = format!("ca_{}", &suffix_a[..10]);
    let suffix_b = Uuid::new_v4().simple().to_string();
    let user_b_name = format!("cb_{}", &suffix_b[..10]);

    // Register User A
    let reg_a = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/register")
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
    let a_token = response_json(reg_a).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    // Register User B
    let reg_b = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/register")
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
    let b_token = response_json(reg_b).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    // User B creates a post
    let post_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/posts")
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "caption": "Post for comment delete test",
                        "media": [{
                            "media_url": "http://127.0.0.1:9000/fungram-media/pic2.jpg",
                            "media_type": "image/jpeg"
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_resp.status(), StatusCode::CREATED);
    let post_id = response_json(post_resp).await["id"]
        .as_str()
        .unwrap()
        .to_string();

    // User A creates a comment
    let comment_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/posts/{post_id}/comments"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "body": "My comment" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(comment_resp.status(), StatusCode::CREATED);
    let comment_id = response_json(comment_resp).await["id"]
        .as_str()
        .unwrap()
        .to_string();

    // User B tries to delete User A's comment -> 403 FORBIDDEN
    let forbidden_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/comments/{comment_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {b_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
    let forbidden_body = response_json(forbidden_resp).await;
    assert_eq!(forbidden_body["error"]["code"], "FORBIDDEN");

    // User A deletes own comment -> 204 NO CONTENT
    let delete_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/comments/{comment_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(delete_resp.status(), StatusCode::NO_CONTENT);

    // Deleting again -> 404 NOT FOUND
    let second_del = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/comments/{comment_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {a_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second_del.status(), StatusCode::NOT_FOUND);
}
