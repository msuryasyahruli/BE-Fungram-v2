use std::time::{Duration, Instant};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        FromRequestParts, State,
    },
    http::{header, request::Parts},
    response::Response,
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    auth::jwt::verify_access_token,
    dm,
    error::AppError,
    extract::AppQuery,
    notifications::repo::user_events_channel,
    state::AppState,
    ws::{pubsub, DmTypingData, WsClientFrame, WsServerEvent, PRESENCE_TTL_SECS},
};

#[derive(Debug, Deserialize)]
struct WsQuery {
    token: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct WsAuthUser {
    pub user_id: Uuid,
}

impl FromRequestParts<AppState> for WsAuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header_token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|raw| raw.strip_prefix("Bearer "))
            .map(str::to_owned);

        let token = match header_token {
            Some(t) => t,
            None => {
                let AppQuery(query) = AppQuery::<WsQuery>::from_request_parts(parts, state)
                    .await
                    .map_err(|_| AppError::Unauthorized)?;
                query.token.ok_or(AppError::Unauthorized)?
            }
        };

        let user_id = verify_access_token(&token, &state.config.jwt_secret)?;
        Ok(WsAuthUser { user_id })
    }
}

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(ws_handler))
}

pub async fn ws_handler(
    auth: WsAuthUser,
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state, auth.user_id))
}

async fn handle_socket(socket: WebSocket, state: AppState, user_id: Uuid) {
    let presence_state = state.clone();
    tokio::spawn(async move {
        pubsub::set_presence(&presence_state, user_id, PRESENCE_TTL_SECS).await;
    });

    let (mut ws_sender, mut ws_receiver) = socket.split();
    let (tx, mut rx) = mpsc::channel::<String>(64);

    let pubsub_redis = state.redis.clone();
    let pubsub_tx = tx.clone();
    let channel = user_events_channel(user_id);

    let mut pubsub_task = tokio::spawn(async move {
        let mut pubsub = match pubsub_redis.get_async_pubsub().await {
            Ok(ps) => ps,
            Err(err) => {
                tracing::warn!(channel = %channel, error = %err, "failed to open redis pubsub connection");
                return;
            }
        };

        if let Err(err) = pubsub.subscribe(&channel).await {
            tracing::warn!(channel = %channel, error = %err, "failed to subscribe to redis user channel");
            return;
        }

        let mut stream = pubsub.on_message();
        while let Some(msg) = stream.next().await {
            match msg.get_payload::<String>() {
                Ok(payload) => {
                    if pubsub_tx.send(payload).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    tracing::warn!(channel = %channel, error = %err, "failed to decode redis pubsub payload");
                }
            }
        }
    });

    let mut presence_interval = tokio::time::interval(Duration::from_secs(PRESENCE_TTL_SECS / 2));
    presence_interval.tick().await;
    let idle_timeout = Duration::from_secs(PRESENCE_TTL_SECS * 2);
    let mut last_seen = Instant::now();
    let mut pubsub_active = true;

    loop {
        tokio::select! {
            outbound = rx.recv() => {
                match outbound {
                    Some(payload) => {
                        if ws_sender.send(Message::Text(payload.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            res = &mut pubsub_task, if pubsub_active => {
                pubsub_active = false;
                tracing::warn!(user_id = %user_id, result = ?res, "redis pubsub task ended, closing websocket");
                let _ = ws_sender.send(Message::Close(None)).await;
                break;
            }
            _ = presence_interval.tick() => {
                if last_seen.elapsed() >= idle_timeout {
                    tracing::debug!(user_id = %user_id, "closing idle websocket");
                    let _ = ws_sender.send(Message::Close(None)).await;
                    break;
                }
                let presence_state = state.clone();
                tokio::spawn(async move {
                    pubsub::set_presence(&presence_state, user_id, PRESENCE_TTL_SECS).await;
                });
                if ws_sender.send(Message::Ping(Default::default())).await.is_err() {
                    break;
                }
            }
            inbound = ws_receiver.next() => {
                match inbound {
                    Some(Ok(Message::Text(text))) => {
                        last_seen = Instant::now();
                        handle_client_text(&state, user_id, &text, &tx).await;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_seen = Instant::now();
                        if ws_sender.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_seen = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => {
                        tracing::debug!(user_id = %user_id, error = %err, "websocket receive error");
                        break;
                    }
                    Some(Ok(_)) => {
                        last_seen = Instant::now();
                    }
                }
            }
        }
    }

    if pubsub_active {
        pubsub_task.abort();
    }
    pubsub::clear_presence(&state, user_id).await;
}

async fn handle_client_text(
    state: &AppState,
    user_id: Uuid,
    text: &str,
    tx: &mpsc::Sender<String>,
) {
    let frame = match serde_json::from_str::<WsClientFrame>(text) {
        Ok(frame) => frame,
        Err(err) => {
            tracing::debug!(user_id = %user_id, error = %err, "ignoring invalid ws client frame");
            return;
        }
    };

    match frame {
        WsClientFrame::DmMessage {
            conversation_id,
            body,
            media_url,
        } => {
            let (clean_body, clean_media) =
                match dm::validate_message_content(body.as_deref(), media_url.as_deref()) {
                    Ok(validated) => validated,
                    Err(err) => {
                        tracing::debug!(user_id = %user_id, error = %err, "invalid ws dm.message");
                        return;
                    }
                };

            match dm::repo::create_message(state, conversation_id, user_id, clean_body, clean_media)
                .await
            {
                Ok(message) => {
                    if let Ok(payload) = serde_json::to_string(&WsServerEvent::DmMessage(message)) {
                        if let Err(err) = tx.try_send(payload) {
                            tracing::warn!(
                                user_id = %user_id,
                                conversation_id = %conversation_id,
                                error = %err,
                                "dropping ws dm.message echo because outbound queue is full or closed"
                            );
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        user_id = %user_id,
                        conversation_id = %conversation_id,
                        error = %err,
                        "failed to persist ws dm.message"
                    );
                }
            }
        }
        WsClientFrame::DmTyping { conversation_id } => {
            if let Err(err) = dm::repo::verify_participant(&state.db, conversation_id, user_id).await
            {
                tracing::debug!(
                    user_id = %user_id,
                    conversation_id = %conversation_id,
                    error = %err,
                    "ignoring ws dm.typing for unauthorized conversation"
                );
                return;
            }

            if let Ok(recipients) =
                dm::repo::get_other_participants(&state.db, conversation_id, user_id).await
            {
                let event = WsServerEvent::DmTyping(DmTypingData {
                    conversation_id,
                    user_id,
                });
                for recipient_id in recipients {
                    pubsub::publish_user_event(state, recipient_id, &event).await;
                }
            }
        }
        WsClientFrame::DmRead { conversation_id } => {
            if let Err(err) =
                dm::repo::mark_conversation_read(state, conversation_id, user_id).await
            {
                tracing::warn!(
                    user_id = %user_id,
                    conversation_id = %conversation_id,
                    error = %err,
                    "failed to process ws dm.read"
                );
            }
        }
    }
}
