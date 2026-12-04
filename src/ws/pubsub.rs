use uuid::Uuid;

use crate::{
    notifications::repo::user_events_channel,
    state::AppState,
    ws::{presence_key, WsServerEvent},
};

pub async fn set_presence(state: &AppState, user_id: Uuid, ttl_secs: u64) {
    let key = presence_key(user_id);
    let key_clone = key.clone();
    if let Err(err) = state
        .with_redis(|mut conn| async move {
            redis::AsyncCommands::set_ex::<_, _, ()>(&mut conn, &key_clone, "online", ttl_secs).await
        })
        .await
    {
        tracing::warn!(key = %key, error = %err, "failed to set presence key in redis");
    }
}

pub async fn clear_presence(state: &AppState, user_id: Uuid) {
    let key = presence_key(user_id);
    let key_clone = key.clone();
    if let Err(err) = state
        .with_redis(|mut conn| async move {
            redis::AsyncCommands::del::<_, ()>(&mut conn, &key_clone).await
        })
        .await
    {
        tracing::warn!(key = %key, error = %err, "failed to delete presence key in redis");
    }
}

pub async fn publish_user_event(
    state: &AppState,
    recipient_id: Uuid,
    event: &WsServerEvent,
) {
    let channel = user_events_channel(recipient_id);
    let payload = match serde_json::to_string(event) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(channel = %channel, error = %err, "failed to serialize ws server event");
            return;
        }
    };

    let publish_channel = channel.clone();
    if let Err(err) = state
        .with_redis(|mut conn| async move {
            redis::AsyncCommands::publish::<_, _, ()>(&mut conn, &publish_channel, payload).await
        })
        .await
    {
        tracing::warn!(channel = %channel, error = %err, "failed to publish ws event to redis");
    }
}
