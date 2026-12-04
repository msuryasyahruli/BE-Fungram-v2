mod common;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    body::{Body, Bytes},
    http::{header, Request, StatusCode},
};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, Message as WsMessage},
    MaybeTlsStream, WebSocketStream,
};
use tower::ServiceExt;
use uuid::Uuid;

use fungram_api::{
    auth::jwt::issue_access_token,
    build_router,
    dm::MessageResponse,
    notifications::{repo::user_events_channel, NotificationResponse},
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

    AppState::new(db, redis, s3, config)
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
        .uri("/api/v2/ws")
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = response_json(resp).await;
    assert_eq!(body["error"]["code"], "UNAUTHORIZED");

    // Invalid query token
    let req = Request::builder()
        .method("GET")
        .uri("/api/v2/ws?token=bad")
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
        .uri("/api/v2/conversations")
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
        .uri(format!("/api/v2/conversations/{conversation_id}/messages"))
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
        .uri(format!("/api/v2/conversations/{conversation_id}/messages"))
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

#[tokio::test]
async fn send_message_rejects_unsafe_or_invalid_media_url() {
    let state = offline_state();
    let user_id = Uuid::new_v4();
    let conversation_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();
    let app = fungram_api::build_router(state);

    for bad_url in ["javascript:alert(1)", "not-a-url"] {
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/v2/conversations/{conversation_id}/messages"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "body": null, "media_url": bad_url }).to_string(),
            ))
            .unwrap();

        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = response_json(resp).await;
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
        assert!(body["error"]["details"]["media_url"].is_array());
    }
}

#[tokio::test]
async fn ws_upgrade_and_ping_pong_lifecycle_over_tcp() {
    let mut config = common::test_config("postgres://localhost/test".to_string());
    config.redis_url = "redis://127.0.0.1:1/".to_string();
    let config = Arc::new(config);
    let db = PgPoolOptions::new()
        .connect_lazy(&config.database_url)
        .expect("lazy pg pool");
    let redis = redis::Client::open(config.redis_url.as_str()).expect("redis client");
    let s3 = common::test_s3_client(&config);
    let state = AppState::new(db, redis, s3, config);

    let user_id = Uuid::new_v4();
    let token = issue_access_token(user_id, &state.config.jwt_secret, 900).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            build_router(state).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    // Unauthenticated upgrade fails with 401
    let unauth_err = connect_async(format!("ws://{addr}/api/v2/ws"))
        .await
        .expect_err("unauthenticated websocket handshake must fail");
    match unauth_err {
        WsError::Http(resp) => assert_eq!(resp.status(), StatusCode::UNAUTHORIZED),
        other => panic!("expected HTTP 401 rejection, got {other:?}"),
    }

    // Authenticated upgrade succeeds and handles Ping/Pong + Close even with unreachable Redis
    let (mut ws, resp) = connect_async(format!("ws://{addr}/api/v2/ws?token={token}"))
        .await
        .expect("authenticated websocket upgrade should succeed");
    assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);

    ws.send(WsMessage::Ping(Bytes::from_static(b"ws-ping")))
        .await
        .expect("send ping");

    let frame = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("timed out waiting for pong")
        .expect("ws stream open")
        .expect("valid ws frame");
    assert_eq!(frame, WsMessage::Pong(Bytes::from_static(b"ws-ping")));

    ws.send(WsMessage::Close(None)).await.expect("send close");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.close(None)).await;
    server.abort();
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
        .uri("/api/v2/conversations")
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
        .uri("/api/v2/conversations")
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
        .uri(format!("/api/v2/conversations/{conv_id}/messages"))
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
        .uri("/api/v2/conversations")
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
        .uri(format!("/api/v2/conversations/{conv_id}/messages"))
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
        .uri(format!("/api/v2/conversations/{conv_id}/read"))
        .header(header::AUTHORIZATION, format!("Bearer {token_b}"))
        .body(Body::empty())
        .unwrap();

    let read_resp = app_ctx.router.clone().oneshot(read_req).await.unwrap();
    assert_eq!(read_resp.status(), StatusCode::NO_CONTENT);

    // User C (non-participant) calling GET /api/v2/conversations/{id}/messages returns 403 FORBIDDEN
    let forbidden_req = Request::builder()
        .method("GET")
        .uri(format!("/api/v2/conversations/{conv_id}/messages"))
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

async fn recv_ws_json(ws: &mut WebSocketStream<MaybeTlsStream<TcpStream>>) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for ws text event");
        let msg = tokio::time::timeout(remaining, ws.next())
            .await
            .expect("timed out reading ws stream")
            .expect("ws stream closed unexpectedly")
            .expect("ws frame error");
        if let WsMessage::Text(text) = msg {
            return serde_json::from_str(text.as_str()).expect("valid json ws frame");
        }
    }
}

#[tokio::test]
async fn ws_live_pubsub_delivers_dm_and_notification_events() {
    let Some(database_url) = common::test_database_url() else {
        eprintln!(
            "skipping ws_live_pubsub_delivers_dm_and_notification_events: TEST_DATABASE_URL/DATABASE_URL unset"
        );
        return;
    };
    let Some(_) = common::test_redis_url() else {
        eprintln!(
            "skipping ws_live_pubsub_delivers_dm_and_notification_events: TEST_REDIS_URL/REDIS_URL unset"
        );
        return;
    };

    let app_ctx = common::spawn_test_app_with_url(database_url).await;
    let suffix = Uuid::new_v4().simple().to_string();
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();

    for (uid, tag) in [(user_a, "a"), (user_b, "b")] {
        sqlx::query(
            r#"
            INSERT INTO users (id, username, email, password_hash, display_name)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(uid)
        .bind(format!("ws_{tag}_{}", &suffix[..8]))
        .bind(format!("ws_{tag}_{suffix}@example.com"))
        .bind("hashed_password")
        .bind(format!("WS {tag}"))
        .execute(&app_ctx.state.db)
        .await
        .expect("insert test user");
    }

    let token_a = issue_access_token(user_a, &app_ctx.state.config.jwt_secret, 900).unwrap();
    let token_b = issue_access_token(user_b, &app_ctx.state.config.jwt_secret, 900).unwrap();

    // Create conversation between A and B
    let create_req = Request::builder()
        .method("POST")
        .uri("/api/v2/conversations")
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

    // Bind ephemeral TCP listener for live WebSocket server
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router_for_server = app_ctx.router.clone();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router_for_server.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let (mut ws_a, _) = connect_async(format!("ws://{addr}/api/v2/ws?token={token_a}"))
        .await
        .expect("ws_a connect");
    let (mut ws_b, _) = connect_async(format!("ws://{addr}/api/v2/ws?token={token_b}"))
        .await
        .expect("ws_b connect");

    // Wait for Redis Pub/Sub subscriptions to register before publishing events
    let mut redis_conn = app_ctx
        .state
        .get_redis_conn()
        .await
        .expect("cached redis connection");
    let chan_a = user_events_channel(user_a);
    let chan_b = user_events_channel(user_b);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let counts: Vec<(String, i64)> = redis::cmd("PUBSUB")
            .arg("NUMSUB")
            .arg(&chan_a)
            .arg(&chan_b)
            .query_async(&mut redis_conn)
            .await
            .expect("PUBSUB NUMSUB");
        if counts.len() == 2 && counts.iter().all(|(_, count)| *count >= 1) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for redis pubsub subscriptions"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 1. dm.message (sent over WS by A -> echoed to A & delivered via Redis Pub/Sub to B)
    ws_a.send(WsMessage::text(
        json!({
            "event": "dm.message",
            "conversation_id": conv_id,
            "body": "live ws message"
        })
        .to_string(),
    ))
    .await
    .expect("send dm.message");

    let msg_b = recv_ws_json(&mut ws_b).await;
    assert_eq!(msg_b["event"], "dm.message");
    assert_eq!(msg_b["data"]["body"], "live ws message");
    assert_eq!(msg_b["data"]["sender_id"], user_a.to_string());

    let msg_a_echo = recv_ws_json(&mut ws_a).await;
    assert_eq!(msg_a_echo["event"], "dm.message");
    assert_eq!(msg_a_echo["data"]["body"], "live ws message");

    // 2. dm.typing (sent over WS by A -> delivered via Redis Pub/Sub to B)
    ws_a.send(WsMessage::text(
        json!({
            "event": "dm.typing",
            "conversation_id": conv_id
        })
        .to_string(),
    ))
    .await
    .expect("send dm.typing");

    let typing_b = recv_ws_json(&mut ws_b).await;
    assert_eq!(typing_b["event"], "dm.typing");
    assert_eq!(typing_b["data"]["conversation_id"], conv_id.to_string());
    assert_eq!(typing_b["data"]["user_id"], user_a.to_string());

    // 3. dm.read (sent over WS by B -> delivered via Redis Pub/Sub to A)
    ws_b.send(WsMessage::text(
        json!({
            "event": "dm.read",
            "conversation_id": conv_id
        })
        .to_string(),
    ))
    .await
    .expect("send dm.read");

    let read_a = recv_ws_json(&mut ws_a).await;
    assert_eq!(read_a["event"], "dm.read");
    assert_eq!(read_a["data"]["conversation_id"], conv_id.to_string());
    assert_eq!(read_a["data"]["user_id"], user_b.to_string());

    // 4. notification.new (A follows B via REST -> delivered via Redis Pub/Sub to B)
    let follow_req = Request::builder()
        .method("POST")
        .uri(format!("/api/v2/users/{user_b}/follow"))
        .header(header::AUTHORIZATION, format!("Bearer {token_a}"))
        .body(Body::empty())
        .unwrap();
    let follow_resp = app_ctx.router.clone().oneshot(follow_req).await.unwrap();
    assert_eq!(follow_resp.status(), StatusCode::NO_CONTENT);

    let notif_b = recv_ws_json(&mut ws_b).await;
    assert_eq!(notif_b["event"], "notification.new");
    assert_eq!(notif_b["data"]["kind"], "follow");
    assert_eq!(notif_b["data"]["actor_id"], user_a.to_string());
    assert_eq!(notif_b["data"]["recipient_id"], user_b.to_string());

    let _ = ws_a.close(None).await;
    let _ = ws_b.close(None).await;
    server.abort();

    sqlx::query("DELETE FROM conversations WHERE id = $1")
        .bind(conv_id)
        .execute(&app_ctx.state.db)
        .await
        .expect("cleanup conversation");
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(&[user_a, user_b][..])
        .execute(&app_ctx.state.db)
        .await
        .expect("cleanup users");
}
