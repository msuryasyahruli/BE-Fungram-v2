use uuid::Uuid;

use crate::{
    notifications::repo::user_events_channel,
    ws::{presence_key, WsServerEvent},
};

pub async fn set_presence(redis: &redis::Client, user_id: Uuid, ttl_secs: u64) {
    let key = presence_key(user_id);
    match redis.get_multiplexed_async_connection().await {
        Ok(mut conn) => {
            if let Err(err) =
                redis::AsyncCommands::set_ex::<_, _, ()>(&mut conn, &key, "online", ttl_secs).await
            {
                tracing::warn!(key = %key, error = %err, "failed to set presence key in redis");
            }
        }
        Err(err) => {
            tracing::warn!(key = %key, error = %err, "failed to connect to redis for presence set");
        }
    }
}

pub async fn clear_presence(redis: &redis::Client, user_id: Uuid) {
    let key = presence_key(user_id);
    match redis.get_multiplexed_async_connection().await {
        Ok(mut conn) => {
            if let Err(err) = redis::AsyncCommands::del::<_, ()>(&mut conn, &key).await {
                tracing::warn!(key = %key, error = %err, "failed to delete presence key in redis");
            }
        }
        Err(err) => {
            tracing::warn!(key = %key, error = %err, "failed to connect to redis for presence clear");
        }
    }
}

pub async fn publish_user_event(
    redis: &redis::Client,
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

    match redis.get_multiplexed_async_connection().await {
        Ok(mut conn) => {
            if let Err(err) =
                redis::AsyncCommands::publish::<_, _, ()>(&mut conn, &channel, payload).await
            {
                tracing::warn!(channel = %channel, error = %err, "failed to publish ws event to redis");
            }
        }
        Err(err) => {
            tracing::warn!(channel = %channel, error = %err, "failed to connect to redis for ws publish");
        }
    }
}
