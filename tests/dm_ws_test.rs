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
    dm::MessageResponse,
    notifications::NotificationResponse,
    state::AppState,
    ws::{presence_key, DmReadData, DmTypingData, WsServerEvent},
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
async fn ws_rejects_unauthenticated_connection() {
    let app = fungram_api::build_router(offline_state());

    // Missing token
    let req = Request::builder()
        .method("GET")
        .uri("/api/v1/ws")
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");

    // Invalid query token
    let req = Request::builder()
        .method("GET")
        .uri("/api/v1/ws?token=bad")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");
}

#[tokio::test]
async fn create_conversation_rejects_self_dm() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/conversations")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "participant_id": user_id }).to_string()))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

#[tokio::test]
async fn send_message_rejects_empty_body_and_no_media() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let conversation_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    // Whitespace body and null media_url -> 422
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/conversations/{conversation_id}/messages"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "body": "   ", "media_url": null }).to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

    // Body > 4000 chars -> 422
    let oversized = "a".repeat(4001);
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/conversations/{conversation_id}/messages"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "body": oversized, "media_url": null }).to_string(),
        ))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

#[test]
fn ws_frame_serialization_and_presence_key() {
    let uid = Uuid::new_v4();
    let conv_id = Uuid::new_v4();
    let msg_id = Uuid::new_v4();
    let now = Utc::now();

    assert_eq!(presence_key(uid), format!("presence:{uid}"));

    let dm_msg = WsServerEvent::DmMessage(MessageResponse {
        id: msg_id,
        conversation_id: conv_id,
        sender_id: uid,
        body: Some("hello".to_string()),
        media_url: None,
        created_at: now,
    });
    let dm_msg_json = serde_json::to_value(&dm_msg).unwrap();
    assert_eq!(dm_msg_json["event"], "dm.message");
    assert_eq!(dm_msg_json["data"]["id"], msg_id.to_string());
    assert_eq!(dm_msg_json["data"]["body"], "hello");

    let dm_typing = WsServerEvent::DmTyping(DmTypingData {
        conversation_id: conv_id,
        user_id: uid,
    });
    let dm_typing_json = serde_json::to_value(&dm_typing).unwrap();
    assert_eq!(dm_typing_json["event"], "dm.typing");
    assert_eq!(dm_typing_json["data"]["conversation_id"], conv_id.to_string());
    assert_eq!(dm_typing_json["data"]["user_id"], uid.to_string());

    let dm_read = WsServerEvent::DmRead(DmReadData {
        conversation_id: conv_id,
        user_id: uid,
        read_at: now,
    });
    let dm_read_json = serde_json::to_value(&dm_read).unwrap();
    assert_eq!(dm_read_json["event"], "dm.read");
    assert_eq!(dm_read_json["data"]["conversation_id"], conv_id.to_string());
    assert_eq!(dm_read_json["data"]["user_id"], uid.to_string());
    assert!(dm_read_json["data"]["read_at"].is_string());

    let notif = WsServerEvent::NotificationNew(NotificationResponse {
        id: Uuid::new_v4(),
        recipient_id: uid,
        actor_id: Uuid::new_v4(),
        kind: "like".to_string(),
        target_id: Some(Uuid::new_v4()),
        read_at: None,
        created_at: now,
    });
    let notif_json = serde_json::to_value(&notif).unwrap();
    assert_eq!(notif_json["event"], "notification.new");
    assert_eq!(notif_json["data"]["kind"], "like");
}

#[tokio::test]
async fn dm_rest_lifecycle_and_participant_isolation() {
    let Some(app_ctx) = common::spawn_test_app().await else {
        return;
    };

    let suffix = Uuid::new_v4().simple().to_string();
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    let user_c = Uuid::new_v4();

    for (uid, tag) in [(user_a, "a"), (user_b, "b"), (user_c, "c")] {
        sqlx::query(
            r#"
            INSERT INTO users (id, username, email, password_hash, display_name)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(uid)
        .bind(format!("dm_{tag}_{}", &suffix[..8]))
        .bind(format!("dm_{tag}_{suffix}@example.com"))
        .bind("hashed_password")
        .bind(format!("User {tag}"))
        .execute(&app_ctx.state.db)
        .await
        .expect("insert test user");
    }

    let token_a = issue_access_token(user_a, &app_ctx.state.config.jwt_secret, 900).unwrap();
    let token_b = issue_access_token(user_b, &app_ctx.state.config.jwt_secret, 900).unwrap();
    let token_c = issue_access_token(user_c, &app_ctx.state.config.jwt_secret, 900).unwrap();

    // User A creates 1-on-1 conversation with B
    let create_req = Request::builder()
        .method("POST")
        .uri("/api/v1/conversations")
        .header(header::AUTHORIZATION, format!("Bearer {token_a}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "participant_id": user_b }).to_string()))
        .unwrap();

    let create_resp = app_ctx.router.clone().oneshot(create_req).await.unwrap();
    assert!(
        create_resp.status() == StatusCode::CREATED || create_resp.status() == StatusCode::OK,
        "unexpected status: {}",
        create_resp.status()
    );
    let conv_json = response_json(create_resp).await;
    let conv_id: Uuid = conv_json["id"].as_str().unwrap().parse().unwrap();

    // User B requesting conversation with A returns same conversation deterministically
    let dup_req = Request::builder()
        .method("POST")
        .uri("/api/v1/conversations")
        .header(header::AUTHORIZATION, format!("Bearer {token_b}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "participant_id": user_a }).to_string()))
        .unwrap();

    let dup_resp = app_ctx.router.clone().oneshot(dup_req).await.unwrap();
    assert_eq!(dup_resp.status(), StatusCode::OK);
    let dup_json = response_json(dup_resp).await;
    assert_eq!(dup_json["id"], conv_id.to_string());

    // User A sends a DM
    let send_req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/conversations/{conv_id}/messages"))
        .header(header::AUTHORIZATION, format!("Bearer {token_a}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "body": "Hey B!", "media_url": null }).to_string(),
        ))
        .unwrap();

    let send_resp = app_ctx.router.clone().oneshot(send_req).await.unwrap();
    assert_eq!(send_resp.status(), StatusCode::CREATED);
    let msg_json = response_json(send_resp).await;
    assert_eq!(msg_json["body"], "Hey B!");
    assert_eq!(msg_json["sender_id"], user_a.to_string());

    // User B lists conversations and sees the conversation
    let list_conv_req = Request::builder()
        .method("GET")
        .uri("/api/v1/conversations")
        .header(header::AUTHORIZATION, format!("Bearer {token_b}"))
        .body(Body::empty())
        .unwrap();

    let list_conv_resp = app_ctx.router.clone().oneshot(list_conv_req).await.unwrap();
    assert_eq!(list_conv_resp.status(), StatusCode::OK);
    let list_conv_json = response_json(list_conv_resp).await;
    let conv_items = list_conv_json["items"].as_array().unwrap();
    assert!(conv_items.iter().any(|c| c["id"] == conv_id.to_string()));

    // User B reads messages
    let list_msg_req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/conversations/{conv_id}/messages"))
        .header(header::AUTHORIZATION, format!("Bearer {token_b}"))
        .body(Body::empty())
        .unwrap();

    let list_msg_resp = app_ctx.router.clone().oneshot(list_msg_req).await.unwrap();
    assert_eq!(list_msg_resp.status(), StatusCode::OK);
    let list_msg_json = response_json(list_msg_resp).await;
    let msgs = list_msg_json["items"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["body"], "Hey B!");

    // User B marks conversation read
    let read_req = Request::builder()
        .method("PATCH")
        .uri(format!("/api/v1/conversations/{conv_id}/read"))
        .header(header::AUTHORIZATION, format!("Bearer {token_b}"))
        .body(Body::empty())
        .unwrap();

    let read_resp = app_ctx.router.clone().oneshot(read_req).await.unwrap();
    assert_eq!(read_resp.status(), StatusCode::NO_CONTENT);

    // User C (non-participant) calling GET /api/v1/conversations/{id}/messages returns 403 FORBIDDEN
    let forbidden_req = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/conversations/{conv_id}/messages"))
        .header(header::AUTHORIZATION, format!("Bearer {token_c}"))
        .body(Body::empty())
        .unwrap();

    let forbidden_resp = app_ctx.router.clone().oneshot(forbidden_req).await.unwrap();
    assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
    let forbidden_json = response_json(forbidden_resp).await;
    assert_eq!(forbidden_json["error"]["code"], "FORBIDDEN");

    // Cleanup test users (cascades to conversations & messages)
    sqlx::query("DELETE FROM conversations WHERE id = $1")
        .bind(conv_id)
        .execute(&app_ctx.state.db)
        .await
        .expect("cleanup conversation");
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(&[user_a, user_b, user_c][..])
        .execute(&app_ctx.state.db)
        .await
        .expect("cleanup users");
}
